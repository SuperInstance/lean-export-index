//! Single-pass streaming scanner and index builder for lean4export 3.1.0
//! NDJSON streams.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::error::IndexError;
use crate::json::{self, Json};
use crate::meta::Meta;
use crate::sha256::{self, Sha256};
use crate::store::{
    decode_expr, EntryTable, ExprNode, ExprWriter, PagedFile, SparseFixedWriter, WriteBackMap,
    EXPR_APP, EXPR_CONST, EXPR_FORALL, EXPR_LAM, EXPR_LEAF, EXPR_LETE, EXPR_MDATA, EXPR_PROJ,
    PAGE_SHIFT,
};
use crate::types::*;
use crate::varint::put_varint;

pub const CHECKPOINT_STRIDE: u32 = 32;

// ---------------------------------------------------------------------------
// Temp workspace
// ---------------------------------------------------------------------------

struct TempWorkspace {
    dir: PathBuf,
}

impl TempWorkspace {
    fn new(base: Option<&Path>) -> io::Result<Self> {
        let root = match base {
            Some(p) => p.to_path_buf(),
            None => std::env::temp_dir(),
        };
        fs::create_dir_all(&root)?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = root.join(format!(
            "lean-export-index-{}-{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir)?;
        Ok(TempWorkspace { dir })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------------------
// Name writer / reader
// ---------------------------------------------------------------------------

struct NameWriter {
    data: BufWriter<File>,
    offsets: SparseFixedWriter,
    data_len: u64,
    flushed_len: u64,
    flushed_off_len: u64,
}

impl NameWriter {
    fn create(data_path: &Path, off_path: &Path) -> io::Result<Self> {
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(data_path)?;
        Ok(NameWriter {
            data: BufWriter::with_capacity(64 * 1024, f),
            offsets: SparseFixedWriter::create(off_path, 8)?,
            data_len: 0,
            flushed_len: 0,
            flushed_off_len: 0,
        })
    }

    /// Record encoding: parent id (u64 LE) + component length (u32 LE) + UTF-8 bytes.
    fn write(&mut self, id: u64, parent: u64, component: &[u8]) -> io::Result<()> {
        if component.len() > u32::MAX as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "name component too long",
            ));
        }
        self.offsets.write_at(id, self.data_len + 1)?;
        self.data.write_all(&parent.to_le_bytes())?;
        self.data
            .write_all(&(component.len() as u32).to_le_bytes())?;
        self.data.write_all(component)?;
        self.data_len += 12 + component.len() as u64;
        Ok(())
    }

    fn flush(&mut self) -> io::Result<((u64, u64), (u64, u64))> {
        let before = (self.flushed_len, self.flushed_off_len);
        self.data.flush()?;
        self.offsets.flush()?;
        self.flushed_len = self.data_len;
        self.flushed_off_len = self.offsets.written_len();
        Ok((before, (self.flushed_len, self.flushed_off_len)))
    }

    #[allow(dead_code)]
    fn finish(mut self) -> io::Result<(u64, u64)> {
        self.data.flush()?;
        let l = self.data_len;
        let o = self.offsets.written_len();
        self.offsets.finish()?;
        Ok((l, o))
    }
}

struct NameReader {
    offsets: EntryTable,
    data: PagedFile,
    cache: HashMap<u64, String>,
    cache_bytes: usize,
    max_cache_bytes: usize,
}

impl NameReader {
    fn open(data_path: &Path, off_path: &Path) -> io::Result<Self> {
        Ok(NameReader {
            offsets: EntryTable::open(off_path, 8, 16)?,
            data: PagedFile::open(data_path, 32)?,
            cache: HashMap::new(),
            cache_bytes: 0,
            max_cache_bytes: 4 << 20,
        })
    }

    fn invalidate(&mut self, before: (u64, u64)) {
        let page = if before.0 == 0 {
            0
        } else {
            before.0.saturating_sub(1) >> PAGE_SHIFT
        };
        self.data.invalidate_from_page(page);
        self.offsets.invalidate_after_byte(before.1);
    }

    fn read_component(&mut self, id: u64) -> Result<(u64, Vec<u8>), IndexError> {
        let raw = self.offsets.get_raw(id)?;
        if raw == 0 {
            return Err(IndexError::UnresolvedName { id });
        }
        let off = raw - 1;
        let mut hdr = [0u8; 12];
        let n = self.data.read_span(off, &mut hdr)?;
        if n < 12 {
            return Err(IndexError::UnresolvedName { id });
        }
        let parent = u64::from_le_bytes(hdr[0..8].try_into().unwrap());
        let len = u32::from_le_bytes(hdr[8..12].try_into().unwrap()) as usize;
        let mut buf = vec![0u8; len];
        let got = self.data.read_span(off + 12, &mut buf)?;
        if got < len {
            return Err(IndexError::UnresolvedName { id });
        }
        Ok((parent, buf))
    }

    fn resolve(&mut self, id: u64) -> Result<String, IndexError> {
        if let Some(s) = self.cache.get(&id) {
            return Ok(s.clone());
        }
        let mut chain: Vec<(u64, Vec<u8>)> = Vec::new();
        let mut cur = id;
        let mut depth = 0usize;
        let base: String;
        loop {
            if cur == 0 {
                base = String::new();
                break;
            }
            if let Some(cached) = self.cache.get(&cur) {
                base = cached.clone();
                break;
            }
            depth += 1;
            if depth > 4096 {
                return Err(IndexError::UnresolvedName { id });
            }
            let (parent, comp) = self.read_component(cur)?;
            chain.push((cur, comp));
            cur = parent;
        }
        let mut out = base;
        for (_, comp) in chain.iter().rev() {
            let s = std::str::from_utf8(comp).map_err(|_| IndexError::UnresolvedName { id })?;
            if out.is_empty() {
                out.push_str(s);
            } else {
                out.push('.');
                out.push_str(s);
            }
        }
        // Bounded component cache (clear when the soft cap is exceeded).
        if self.cache_bytes + out.len() > self.max_cache_bytes {
            self.cache.clear();
            self.cache_bytes = 0;
        }
        if out.len() <= self.max_cache_bytes / 4 {
            self.cache_bytes += out.len();
            self.cache.insert(id, out.clone());
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// Expression reader (bounded page caches over temp files)
// ---------------------------------------------------------------------------

struct ExprReader {
    offsets: EntryTable,
    data: PagedFile,
}

impl ExprReader {
    fn open(
        data_path: &Path,
        off_path: &Path,
        data_pages: usize,
        off_pages: usize,
    ) -> io::Result<Self> {
        Ok(ExprReader {
            offsets: EntryTable::open(off_path, 8, off_pages)?,
            data: PagedFile::open(data_path, data_pages)?,
        })
    }

    fn invalidate(&mut self, before: (u64, u64)) {
        let page = if before.0 == 0 {
            0
        } else {
            before.0.saturating_sub(1) >> PAGE_SHIFT
        };
        self.data.invalidate_from_page(page);
        self.offsets.invalidate_after_byte(before.1);
    }

    fn read_node(&mut self, id: u64, line: u64) -> Result<ExprNode, IndexError> {
        let raw = self.offsets.get_raw(id)?;
        if raw == 0 {
            return Err(IndexError::MalformedExpr {
                line,
                message: format!("expression id {id} is referenced but was never defined"),
            });
        }
        let off = raw - 1;
        let page_idx = off >> PAGE_SHIFT;
        let pos = (off & ((1 << PAGE_SHIFT) - 1)) as usize;
        let page = self.data.page(page_idx)?;
        if pos >= page.len() {
            return Err(IndexError::MalformedExpr {
                line,
                message: format!("expression id {id} points past end of expression table"),
            });
        }
        decode_expr(&page[pos..]).map_err(|m| IndexError::MalformedExpr { line, message: m })
    }
}

// ---------------------------------------------------------------------------
// Name entries: chunked external sort
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Entry {
    name: String,
    record: u32,
    kind: u8,
    role: u8,
}

struct EntryChunker {
    dir: PathBuf,
    chunk: Vec<Entry>,
    used: usize,
    budget: usize,
    next_run: usize,
    runs: Vec<PathBuf>,
}

impl EntryChunker {
    fn new(dir: PathBuf, budget: usize) -> Self {
        EntryChunker {
            dir,
            chunk: Vec::new(),
            used: 0,
            budget: budget.max(64 * 1024),
            next_run: 0,
            runs: Vec::new(),
        }
    }

    fn push(&mut self, e: Entry) -> Result<(), IndexError> {
        let sz = e.name.len() + 32;
        if !self.chunk.is_empty() && self.used + sz > self.budget {
            self.flush_run()?;
        }
        self.used += sz;
        self.chunk.push(e);
        Ok(())
    }

    fn flush_run(&mut self) -> Result<(), IndexError> {
        if self.chunk.is_empty() {
            return Ok(());
        }
        self.chunk.sort_by(|a, b| {
            a.name
                .as_bytes()
                .cmp(b.name.as_bytes())
                .then(a.record.cmp(&b.record))
                .then(a.role.cmp(&b.role))
        });
        let path = self.dir.join(format!("run-{}.bin", self.next_run));
        self.next_run += 1;
        let f = File::create(&path)?;
        let mut w = BufWriter::with_capacity(64 * 1024, f);
        for e in self.chunk.drain(..) {
            let len = u32::try_from(e.name.len())
                .map_err(|_| IndexError::IndexTooLarge("name entry length".into()))?;
            w.write_all(&e.record.to_le_bytes())?;
            w.write_all(&[e.kind, e.role])?;
            w.write_all(&len.to_le_bytes())?;
            w.write_all(e.name.as_bytes())?;
        }
        w.flush()?;
        self.runs.push(path);
        self.used = 0;
        Ok(())
    }

    fn finish_runs(&mut self) -> Result<Vec<PathBuf>, IndexError> {
        self.flush_run()?;
        Ok(std::mem::take(&mut self.runs))
    }
}

fn read_run_entry(r: &mut BufReader<File>) -> Result<Option<Entry>, IndexError> {
    let mut hdr = [0u8; 10];
    let mut got = 0usize;
    while got < 10 {
        let n = r.read(&mut hdr[got..])?;
        if n == 0 {
            if got == 0 {
                return Ok(None);
            }
            return Err(IndexError::BadIndex("truncated sort run".into()));
        }
        got += n;
    }
    let record = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let kind = hdr[4];
    let role = hdr[5];
    let len = u32::from_le_bytes([hdr[6], hdr[7], hdr[8], hdr[9]]) as usize;
    let mut name = vec![0u8; len];
    r.read_exact(&mut name)?;
    let name = String::from_utf8(name)
        .map_err(|_| IndexError::BadIndex("non-UTF-8 name in sort run".into()))?;
    Ok(Some(Entry {
        name,
        record,
        kind,
        role,
    }))
}

struct HeapItem {
    entry: Entry,
    run: usize,
}

impl PartialEq for HeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.entry.name == other.entry.name && self.run == other.run
    }
}
impl Eq for HeapItem {}
impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        // BinaryHeap is a max-heap: reverse so the smallest name is popped.
        self.entry
            .name
            .as_bytes()
            .cmp(other.entry.name.as_bytes())
            .reverse()
            .then_with(|| other.run.cmp(&self.run))
    }
}
impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct MergedNames {
    entry_count: u64,
    #[allow(dead_code)]
    blob_len: u64,
    duplicates_skipped: u64,
}

fn merge_runs(
    runs: &[PathBuf],
    dir_tmp: &Path,
    meta_tmp: &Path,
    blob_tmp: &Path,
    rev_tmp: &Path,
    record_count: u64,
) -> Result<MergedNames, IndexError> {
    let mut dir_w = BufWriter::with_capacity(64 * 1024, File::create(dir_tmp)?);
    let mut meta_w = BufWriter::with_capacity(64 * 1024, File::create(meta_tmp)?);
    let mut blob_w = BufWriter::with_capacity(64 * 1024, File::create(blob_tmp)?);
    let mut rev_w = SparseFixedWriter::create(rev_tmp, 4)?;
    let mut readers: Vec<BufReader<File>> = Vec::with_capacity(runs.len());
    let mut heap: BinaryHeap<HeapItem> = BinaryHeap::new();
    for (i, p) in runs.iter().enumerate() {
        let mut r = BufReader::with_capacity(64 * 1024, File::open(p)?);
        if let Some(e) = read_run_entry(&mut r)? {
            heap.push(HeapItem { entry: e, run: i });
        }
        readers.push(r);
    }
    let mut primary_seen = vec![false; record_count as usize];
    let mut last_name: Option<String> = None;
    let mut entry_count: u64 = 0;
    let mut blob_len: u64 = 0;
    let mut duplicates_skipped: u64 = 0;
    while let Some(item) = heap.pop() {
        let e = item.entry;
        let emit = match &last_name {
            Some(prev) => prev.as_bytes() != e.name.as_bytes(),
            None => true,
        };
        if emit {
            if blob_len > u32::MAX as u64 || entry_count > u32::MAX as u64 {
                return Err(IndexError::IndexTooLarge(
                    "names section exceeds u32 offsets".into(),
                ));
            }
            dir_w.write_all(&(blob_len as u32).to_le_bytes())?;
            meta_w.write_all(&e.record.to_le_bytes())?;
            meta_w.write_all(&[e.kind, e.role])?;
            blob_w.write_all(e.name.as_bytes())?;
            blob_len += e.name.len() as u64;
            if e.role == NameRole::Primary as u8 {
                if (e.record as u64) >= record_count {
                    return Err(IndexError::BadIndex(
                        "entry record ordinal out of range".into(),
                    ));
                }
                if !primary_seen[e.record as usize] {
                    primary_seen[e.record as usize] = true;
                    rev_w.write_at(e.record as u64, entry_count)?;
                }
            }
            entry_count += 1;
            last_name = Some(e.name);
        } else {
            duplicates_skipped += 1;
        }
        if let Some(next) = read_run_entry(&mut readers[item.run])? {
            heap.push(HeapItem {
                entry: next,
                run: item.run,
            });
        }
    }
    if blob_len > u32::MAX as u64 {
        return Err(IndexError::IndexTooLarge(
            "names blob exceeds u32 offsets".into(),
        ));
    }
    dir_w.write_all(&(blob_len as u32).to_le_bytes())?;
    dir_w.flush()?;
    meta_w.flush()?;
    blob_w.flush()?;
    rev_w.finish()?;
    if let Some(pos) = primary_seen.iter().position(|&b| !b) {
        return Err(IndexError::BadIndex(format!(
            "declaration record {pos} has no primary name entry (name collision?)"
        )));
    }
    Ok(MergedNames {
        entry_count,
        blob_len,
        duplicates_skipped,
    })
}

// ---------------------------------------------------------------------------
// Declaration parsing helpers
// ---------------------------------------------------------------------------

struct NameReg {
    id: u64,
    role: NameRole,
}

struct ParsedDecl {
    #[allow(dead_code)]
    kind: DeclKind,
    names: Vec<NameReg>,
    roots: Vec<u64>,
    all_ids: Vec<u64>,
    type_expr: Option<u64>,
    value_expr: Option<u64>,
}

fn get_u64(
    obj: &Json<'_>,
    key: &'static str,
    line: u64,
    record: &'static str,
) -> Result<u64, IndexError> {
    obj.get(key)
        .and_then(|v| v.as_u64())
        .ok_or(IndexError::MissingField {
            line,
            record,
            field: key,
        })
}

fn get_i64(
    obj: &Json<'_>,
    key: &'static str,
    line: u64,
    record: &'static str,
) -> Result<i64, IndexError> {
    obj.get(key)
        .and_then(|v| v.as_i64())
        .ok_or(IndexError::MissingField {
            line,
            record,
            field: key,
        })
}

fn get_str<'a>(
    obj: &'a Json<'a>,
    key: &'static str,
    line: u64,
    record: &'static str,
) -> Result<&'a str, IndexError> {
    obj.get(key)
        .and_then(|v| v.as_str())
        .ok_or(IndexError::MissingField {
            line,
            record,
            field: key,
        })
}

fn get_array<'a>(
    obj: &'a Json<'a>,
    key: &'static str,
    line: u64,
    record: &'static str,
) -> Result<&'a [Json<'a>], IndexError> {
    obj.get(key)
        .and_then(|v| v.as_array())
        .ok_or(IndexError::MissingField {
            line,
            record,
            field: key,
        })
}

fn opt_all_ids(inner: &Json<'_>, line: u64, record: &'static str) -> Result<Vec<u64>, IndexError> {
    let mut out = Vec::new();
    if let Some(v) = inner.get("all") {
        let arr = v.as_array().ok_or(IndexError::MissingField {
            line,
            record,
            field: "all",
        })?;
        for item in arr {
            out.push(item.as_u64().ok_or(IndexError::MissingField {
                line,
                record,
                field: "all",
            })?);
        }
    }
    Ok(out)
}

fn parse_decl(value: &Json<'_>, kind: DeclKind, line: u64) -> Result<ParsedDecl, IndexError> {
    let key = kind.as_str();
    let record = key;
    let inner = value.get(key).ok_or(IndexError::MissingField {
        line,
        record,
        field: key,
    })?;
    let mut names = Vec::new();
    let mut roots = Vec::new();
    let mut all_ids = Vec::new();
    let mut type_expr = None;
    let mut value_expr = None;
    match kind {
        DeclKind::Axiom => {
            let name = get_u64(inner, "name", line, record)?;
            let ty = get_u64(inner, "type", line, record)?;
            names.push(NameReg {
                id: name,
                role: NameRole::Primary,
            });
            roots.push(ty);
            type_expr = Some(ty);
        }
        DeclKind::Def | DeclKind::Thm | DeclKind::Opaque => {
            let name = get_u64(inner, "name", line, record)?;
            let ty = get_u64(inner, "type", line, record)?;
            let val = get_u64(inner, "value", line, record)?;
            names.push(NameReg {
                id: name,
                role: NameRole::Primary,
            });
            roots.push(ty);
            roots.push(val);
            all_ids = opt_all_ids(inner, line, record)?;
            type_expr = Some(ty);
            value_expr = Some(val);
        }
        DeclKind::Quot => {
            let name = get_u64(inner, "name", line, record)?;
            let ty = get_u64(inner, "type", line, record)?;
            names.push(NameReg {
                id: name,
                role: NameRole::Primary,
            });
            roots.push(ty);
            type_expr = Some(ty);
        }
        DeclKind::Inductive => {
            let types = get_array(inner, "types", line, record)?;
            let ctors = get_array(inner, "ctors", line, record)?;
            let recs = get_array(inner, "recs", line, record)?;
            if types.is_empty() {
                return Err(IndexError::MissingField {
                    line,
                    record,
                    field: "types",
                });
            }
            for (i, t) in types.iter().enumerate() {
                let name = get_u64(t, "name", line, record)?;
                let ty = get_u64(t, "type", line, record)?;
                names.push(NameReg {
                    id: name,
                    role: if i == 0 {
                        NameRole::Primary
                    } else {
                        NameRole::InductiveType
                    },
                });
                roots.push(ty);
                if i == 0 {
                    type_expr = Some(ty);
                }
                all_ids.extend(opt_all_ids(t, line, record)?);
            }
            for c in ctors {
                let name = get_u64(c, "name", line, record)?;
                let ty = get_u64(c, "type", line, record)?;
                names.push(NameReg {
                    id: name,
                    role: NameRole::Constructor,
                });
                roots.push(ty);
                all_ids.extend(opt_all_ids(c, line, record)?);
            }
            for r in recs {
                let name = get_u64(r, "name", line, record)?;
                let ty = get_u64(r, "type", line, record)?;
                names.push(NameReg {
                    id: name,
                    role: NameRole::Recursor,
                });
                roots.push(ty);
                all_ids.extend(opt_all_ids(r, line, record)?);
                if let Some(rules) = r.get("rules") {
                    let rules = rules.as_array().ok_or(IndexError::MissingField {
                        line,
                        record,
                        field: "rules",
                    })?;
                    for rule in rules {
                        let rhs = get_u64(rule, "rhs", line, record)?;
                        roots.push(rhs);
                    }
                }
            }
        }
    }
    Ok(ParsedDecl {
        kind,
        names,
        roots,
        all_ids,
        type_expr,
        value_expr,
    })
}

fn decode_expr_json(value: &Json<'_>, line: u64) -> Result<ExprNode, IndexError> {
    let err = |msg: &str| IndexError::MalformedExpr {
        line,
        message: msg.to_string(),
    };
    if let Some(c) = value.get("const") {
        let name = get_u64(c, "name", line, "const").map_err(|_| err("const.name"))?;
        return Ok(ExprNode {
            tag: EXPR_CONST,
            const_name: Some(name),
            ..Default::default()
        });
    }
    if let Some(a) = value.get("app") {
        let f = get_u64(a, "fn", line, "app").map_err(|_| err("app.fn"))?;
        let g = get_u64(a, "arg", line, "app").map_err(|_| err("app.arg"))?;
        let mut n = ExprNode {
            tag: EXPR_APP,
            n_children: 2,
            ..Default::default()
        };
        n.children[0] = f;
        n.children[1] = g;
        return Ok(n);
    }
    if let Some(l) = value.get("lam") {
        let t = get_u64(l, "type", line, "lam").map_err(|_| err("lam.type"))?;
        let b = get_u64(l, "body", line, "lam").map_err(|_| err("lam.body"))?;
        let mut n = ExprNode {
            tag: EXPR_LAM,
            n_children: 2,
            ..Default::default()
        };
        n.children[0] = t;
        n.children[1] = b;
        return Ok(n);
    }
    if let Some(f) = value.get("forallE") {
        let t = get_u64(f, "type", line, "forallE").map_err(|_| err("forallE.type"))?;
        let b = get_u64(f, "body", line, "forallE").map_err(|_| err("forallE.body"))?;
        let mut n = ExprNode {
            tag: EXPR_FORALL,
            n_children: 2,
            ..Default::default()
        };
        n.children[0] = t;
        n.children[1] = b;
        return Ok(n);
    }
    if let Some(l) = value.get("letE") {
        let t = get_u64(l, "type", line, "letE").map_err(|_| err("letE.type"))?;
        let v = get_u64(l, "value", line, "letE").map_err(|_| err("letE.value"))?;
        let b = get_u64(l, "body", line, "letE").map_err(|_| err("letE.body"))?;
        let mut n = ExprNode {
            tag: EXPR_LETE,
            n_children: 3,
            ..Default::default()
        };
        n.children[0] = t;
        n.children[1] = v;
        n.children[2] = b;
        return Ok(n);
    }
    if let Some(p) = value.get("proj") {
        let s = get_u64(p, "struct", line, "proj").map_err(|_| err("proj.struct"))?;
        let tn = get_u64(p, "typeName", line, "proj").map_err(|_| err("proj.typeName"))?;
        let mut n = ExprNode {
            tag: EXPR_PROJ,
            n_children: 1,
            const_name: Some(tn),
            ..Default::default()
        };
        n.children[0] = s;
        return Ok(n);
    }
    if let Some(m) = value.get("mdata") {
        let e = get_u64(m, "expr", line, "mdata").map_err(|_| err("mdata.expr"))?;
        let mut n = ExprNode {
            tag: EXPR_MDATA,
            n_children: 1,
            ..Default::default()
        };
        n.children[0] = e;
        return Ok(n);
    }
    // Leaf expression records: validate the payload type, not just presence.
    // `sort` and `bvar` carry non-negative integer ids; `natVal` is the decimal
    // string of a natural; `strVal` is a string literal.
    if let Some(s) = value.get("sort") {
        if s.as_u64().is_none() {
            return Err(err("sort is not a non-negative integer level id"));
        }
        return Ok(ExprNode {
            tag: EXPR_LEAF,
            ..Default::default()
        });
    }
    if let Some(b) = value.get("bvar") {
        if b.as_u64().is_none() {
            return Err(err("bvar is not a non-negative integer de Bruijn index"));
        }
        return Ok(ExprNode {
            tag: EXPR_LEAF,
            ..Default::default()
        });
    }
    if let Some(n) = value.get("natVal") {
        match n.as_str() {
            Some(s) if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) => {
                return Ok(ExprNode {
                    tag: EXPR_LEAF,
                    ..Default::default()
                });
            }
            _ => return Err(err("natVal is not a non-negative decimal string")),
        }
    }
    if let Some(st) = value.get("strVal") {
        if st.as_str().is_none() {
            return Err(err("strVal is not a string"));
        }
        return Ok(ExprNode {
            tag: EXPR_LEAF,
            ..Default::default()
        });
    }
    Err(err("unrecognised expression shape"))
}

// ---------------------------------------------------------------------------
// IndexBuilder
// ---------------------------------------------------------------------------

struct Checkpoint {
    rec_rel_offset: u64,
    line: u64,
    byte_off: u64,
}

pub struct IndexBuilder {
    opts: BuildOptions,
    ws: TempWorkspace,
    name_writer: NameWriter,
    name_reader: NameReader,
    expr_writer: ExprWriter,
    expr_reader: ExprReader,
    const_map: WriteBackMap,
    entries: EntryChunker,
    rec_writer: BufWriter<File>,
    rec_path: PathBuf,
    rec_pos: u64,
    checkpoints: Vec<Checkpoint>,
    prev_line: u64,
    prev_byte: u64,
    // counters
    sha: Sha256,
    meta: Option<Meta>,
    total_bytes: u64,
    valid_lines: u64,
    decl_records: u64,
    kinds: KindCounts,
    name_records: u64,
    level_records: u64,
    expr_records: u64,
    meta_records: u64,
    unknown_records: u64,
    unresolved_const_refs: u64,
    trailing_partial_bytes: u64,
    max_line_bytes: u64,
    windows: Vec<WindowStats>,
    cur_win: WindowStats,
    elapsed_secs: f64,
    fed: bool,
    // scratch
    rec_scratch: Vec<u8>,
    stack: Vec<u64>,
    seen: HashSet<u64>,
    targets: Vec<u32>,
}

impl IndexBuilder {
    pub fn new(opts: BuildOptions) -> Result<Self, IndexError> {
        let ws = TempWorkspace::new(opts.tmp_dir.as_deref())?;
        let name_data = ws.path("names.dat");
        let name_off = ws.path("names.off");
        let expr_data = ws.path("exprs.dat");
        let expr_off = ws.path("exprs.off");
        let const_map = ws.path("const.map");
        let rec_path = ws.path("records.tmp");
        let name_writer = NameWriter::create(&name_data, &name_off)?;
        let expr_writer = ExprWriter::create(&expr_data, &expr_off)?;
        let const_map = WriteBackMap::create(&const_map, opts.const_map_cache_pages)?;
        let rec_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&rec_path)?;
        let rec_writer = BufWriter::with_capacity(128 * 1024, rec_file);
        let name_reader = NameReader::open(&name_data, &name_off)?;
        let expr_reader = ExprReader::open(
            &expr_data,
            &expr_off,
            opts.expr_data_cache_pages,
            opts.expr_off_cache_pages,
        )?;
        let runs_dir = ws.path("runs");
        fs::create_dir_all(&runs_dir)?;
        let entries = EntryChunker::new(runs_dir, opts.entry_chunk_bytes);
        Ok(IndexBuilder {
            opts,
            ws,
            name_writer,
            name_reader,
            expr_writer,
            expr_reader,
            const_map,
            entries,
            rec_writer,
            rec_path,
            rec_pos: 0,
            checkpoints: Vec::new(),
            prev_line: 0,
            prev_byte: 0,
            sha: Sha256::new(),
            meta: None,
            total_bytes: 0,
            valid_lines: 0,
            decl_records: 0,
            kinds: KindCounts::default(),
            name_records: 0,
            level_records: 0,
            expr_records: 0,
            meta_records: 0,
            unknown_records: 0,
            unresolved_const_refs: 0,
            trailing_partial_bytes: 0,
            max_line_bytes: 0,
            windows: Vec::new(),
            cur_win: WindowStats {
                index: 0,
                start_line: 1,
                start_byte: 0,
                bytes: 0,
                lines: 0,
                decls: 0,
                expr_records: 0,
                name_records: 0,
                level_records: 0,
                kinds: KindCounts::default(),
            },
            elapsed_secs: 0.0,
            fed: false,
            rec_scratch: Vec::with_capacity(128),
            stack: Vec::new(),
            seen: HashSet::new(),
            targets: Vec::new(),
        })
    }

    pub fn meta(&self) -> Option<&Meta> {
        self.meta.as_ref()
    }

    fn push_window(&mut self) {
        let mut w = std::mem::replace(
            &mut self.cur_win,
            WindowStats {
                index: self.windows.len() as u32 + 1,
                start_line: self.valid_lines + 1,
                start_byte: self.total_bytes,
                bytes: 0,
                lines: 0,
                decls: 0,
                expr_records: 0,
                name_records: 0,
                level_records: 0,
                kinds: KindCounts::default(),
            },
        );
        w.index = self.windows.len() as u32;
        self.windows.push(w);
    }

    fn maybe_close_window(&mut self) {
        if self.cur_win.bytes >= self.opts.window_bytes {
            self.push_window();
        }
    }

    /// Stream-parse a complete NDJSON stream or a prefix. May be called once.
    pub fn feed<R: BufRead>(&mut self, mut reader: R) -> Result<ScanStats, IndexError> {
        if self.fed {
            return Err(IndexError::BadIndex(
                "feed() may only be called once".into(),
            ));
        }
        self.fed = true;
        let start = Instant::now();
        let mut linebuf: Vec<u8> = Vec::with_capacity(64 * 1024);
        // 1-based physical line number of the line currently being processed.
        // Used for error messages and record positions; blank lines increment it
        // but do not count toward valid_lines.
        let mut physical_line = 0u64;
        loop {
            linebuf.clear();
            let n = reader.read_until(b'\n', &mut linebuf)?;
            if n == 0 {
                break;
            }
            physical_line += 1;
            self.sha.update(&linebuf[..n]);
            self.total_bytes += n as u64;
            self.cur_win.bytes += n as u64;
            if n as u64 > self.max_line_bytes {
                self.max_line_bytes = n as u64;
            }
            let line_start = self.total_bytes - n as u64;
            let has_newline = linebuf[n - 1] == b'\n';
            let mut end = if has_newline { n - 1 } else { n };
            if end > 0 && linebuf[end - 1] == b'\r' {
                end -= 1;
            }
            let content = &linebuf[..end];
            let trimmed = trim_ascii_ws(content);
            if trimmed.is_empty() {
                if has_newline {
                    continue;
                } else {
                    self.trailing_partial_bytes = n as u64;
                    break;
                }
            }
            let value = match json::parse(trimmed) {
                Ok(v) => v,
                Err(msg) => {
                    if has_newline {
                        return Err(IndexError::MalformedJson {
                            line: physical_line,
                            message: msg,
                        });
                    }
                    // A truncated final line that does not parse as JSON is a
                    // prefix boundary, not an error.
                    self.trailing_partial_bytes = n as u64;
                    break;
                }
            };
            let record_line = physical_line;
            if self.valid_lines == 0 {
                // First valid line must be the meta header.
                if value.get("meta").is_none() {
                    return Err(IndexError::MissingMeta);
                }
                let text = std::str::from_utf8(trimmed)
                    .map_err(|_| IndexError::MalformedMeta("meta line is not UTF-8".into()))?;
                let meta = Meta::parse(text)?;
                self.meta = Some(meta);
                self.meta_records += 1;
                self.valid_lines += 1;
                self.cur_win.lines += 1;
                self.maybe_close_window();
                continue;
            }
            let value_ref = &value;
            // A line that parses as JSON is a complete record regardless of a
            // trailing newline (documented contract). Reject it here with the
            // same error whether or not it ends in a newline.
            if value_ref.as_object().is_none() {
                return Err(IndexError::MalformedJson {
                    line: record_line,
                    message: "record is not a JSON object".into(),
                });
            }
            let byte_len = content.len() as u64;
            if value_ref.get("in").is_some() {
                self.process_name(value_ref, record_line)?;
            } else if value_ref.get("ie").is_some() {
                self.process_expr(value_ref, record_line)?;
            } else if value_ref.get("il").is_some() {
                self.process_level(value_ref, record_line)?;
            } else if let Some(kind) = top_level_decl_kind(value_ref) {
                self.process_decl(value_ref, kind, record_line, line_start, byte_len)?;
            } else {
                let keys: Vec<&str> = value_ref
                    .as_object()
                    .map(|o| o.iter().map(|(k, _)| *k).collect())
                    .unwrap_or_default();
                self.unknown_records += 1;
                return Err(IndexError::UnknownRecord {
                    line: record_line,
                    keys: keys.join(","),
                });
            }
            self.valid_lines += 1;
            self.cur_win.lines += 1;
            self.maybe_close_window();
        }
        if self.meta.is_none() {
            return Err(IndexError::MissingMeta);
        }
        if self.cur_win.bytes > 0 || self.cur_win.lines > 0 || self.windows.is_empty() {
            self.push_window();
        }
        self.elapsed_secs = start.elapsed().as_secs_f64();
        let mbps = if self.elapsed_secs > 0.0 {
            (self.total_bytes as f64 / 1_000_000.0) / self.elapsed_secs
        } else {
            0.0
        };
        Ok(ScanStats {
            positional: self.positional_stats(),
            window_bytes: self.opts.window_bytes,
            trailing_partial_bytes: self.trailing_partial_bytes,
            complete_input: self.trailing_partial_bytes == 0,
            max_line_bytes: self.max_line_bytes,
            unknown_records: self.unknown_records,
            unresolved_const_refs: self.unresolved_const_refs,
            duplicate_name_entries_skipped: 0,
            elapsed_secs: self.elapsed_secs,
            source_mb_per_sec: mbps,
            peak_rss_bytes: crate::rss::peak_rss_bytes(),
        })
    }

    fn positional_stats(&self) -> PositionalStats {
        PositionalStats {
            bytes: self.total_bytes,
            lines: self.valid_lines,
            decls: self.decl_records,
            kinds: self.kinds,
            name_records: self.name_records,
            level_records: self.level_records,
            expr_records: self.expr_records,
            meta_records: self.meta_records,
            windows: self.windows.clone(),
        }
    }

    fn process_name(&mut self, value: &Json<'_>, line: u64) -> Result<(), IndexError> {
        let id = get_u64(value, "in", line, "name")?;
        let (parent, comp): (u64, Vec<u8>) = if let Some(s) = value.get("str") {
            let pre = get_u64(s, "pre", line, "str")?;
            let text = get_str(s, "str", line, "str")?;
            (pre, text.as_bytes().to_vec())
        } else if let Some(n) = value.get("num") {
            let pre = get_u64(n, "pre", line, "num")?;
            let i = get_i64(n, "i", line, "num")?;
            (pre, i.to_string().into_bytes())
        } else {
            return Err(IndexError::MalformedJson {
                line,
                message: "name record has neither str nor num".into(),
            });
        };
        self.name_writer.write(id, parent, &comp)?;
        self.name_records += 1;
        self.cur_win.name_records += 1;
        Ok(())
    }

    fn process_expr(&mut self, value: &Json<'_>, line: u64) -> Result<(), IndexError> {
        let id = get_u64(value, "ie", line, "expr")?;
        let node = decode_expr_json(value, line)?;
        self.expr_writer.append(id, &node)?;
        self.expr_records += 1;
        self.cur_win.expr_records += 1;
        Ok(())
    }

    fn process_level(&mut self, value: &Json<'_>, line: u64) -> Result<(), IndexError> {
        if value.get("succ").is_none()
            && value.get("max").is_none()
            && value.get("imax").is_none()
            && value.get("param").is_none()
        {
            return Err(IndexError::MalformedJson {
                line,
                message: "level record has no succ/max/imax/param".into(),
            });
        }
        self.level_records += 1;
        self.cur_win.level_records += 1;
        Ok(())
    }

    fn process_decl(
        &mut self,
        value: &Json<'_>,
        kind: DeclKind,
        line: u64,
        line_start: u64,
        byte_len: u64,
    ) -> Result<(), IndexError> {
        let parsed = parse_decl(value, kind, line)?;
        let ordinal = u32::try_from(self.decl_records)
            .map_err(|_| IndexError::IndexTooLarge("declaration count exceeds u32".into()))?;

        // 1. Name records for this declaration precede it in the stream; make
        //    them visible and resolve the declared names.
        let (before_names, _after) = self.name_writer.flush()?;
        self.name_reader.invalidate(before_names);
        if self.name_reader.max_cache_bytes != self.opts.name_cache_bytes {
            self.name_reader.max_cache_bytes = self.opts.name_cache_bytes.max(64 * 1024);
        }
        let mut resolved: Vec<(u64, NameRole, String)> = Vec::with_capacity(parsed.names.len());
        for reg in &parsed.names {
            let name = self.name_reader.resolve(reg.id)?;
            resolved.push((reg.id, reg.role, name));
        }
        for (id, role, name) in resolved {
            self.entries.push(Entry {
                name,
                record: ordinal,
                kind: kind as u8,
                role: role as u8,
            })?;
            self.const_map.set(id, ordinal as u64 + 1)?;
        }

        // 2. Expression records referenced by this declaration precede it;
        //    flush and invalidate the tail pages so the reader sees them.
        let before_expr = self.expr_writer.flushed_lens();
        let after_expr = self.expr_writer.flush()?;
        if after_expr != before_expr {
            self.expr_reader.invalidate(before_expr);
        }

        // 3. Dependency edges: walk the expression DAG from the type/value
        //    roots (and `all` mutual-group ids), collecting target decls.
        self.targets.clear();
        self.seen.clear();
        self.stack.clear();
        for r in &parsed.roots {
            self.stack.push(*r);
        }
        let mut unresolved: u64 = 0;
        while let Some(e) = self.stack.pop() {
            if !self.seen.insert(e) {
                continue;
            }
            let node = self.expr_reader.read_node(e, line)?;
            if let Some(name_id) = node.const_name {
                let v = self.const_map.get(name_id)?;
                if v == 0 {
                    unresolved += 1;
                } else {
                    let target = (v - 1) as u32;
                    if target != ordinal {
                        if target < ordinal {
                            self.targets.push(target);
                        } else {
                            unresolved += 1;
                        }
                    }
                }
            }
            for &child in &node.children[..node.n_children as usize] {
                self.stack.push(child);
            }
        }
        for id in &parsed.all_ids {
            let v = self.const_map.get(*id)?;
            if v == 0 {
                unresolved += 1;
            } else {
                let target = (v - 1) as u32;
                if target != ordinal {
                    if target < ordinal {
                        self.targets.push(target);
                    } else {
                        unresolved += 1;
                    }
                }
            }
        }
        self.unresolved_const_refs += unresolved;
        self.targets.sort_unstable();
        self.targets.dedup();

        // 4. Serialize the record entry into the temp records section.
        let block_first = ordinal % CHECKPOINT_STRIDE == 0;
        if block_first {
            self.checkpoints.push(Checkpoint {
                rec_rel_offset: self.rec_pos,
                line,
                byte_off: line_start,
            });
        }
        let dl = if block_first {
            0
        } else {
            line - self.prev_line
        };
        let db = if block_first {
            0
        } else {
            line_start - self.prev_byte
        };
        let buf = &mut self.rec_scratch;
        buf.clear();
        buf.push(kind as u8);
        put_varint(buf, parsed.type_expr.map(|x| x + 1).unwrap_or(0));
        put_varint(buf, parsed.value_expr.map(|x| x + 1).unwrap_or(0));
        put_varint(buf, dl);
        put_varint(buf, db);
        put_varint(buf, byte_len);
        put_varint(buf, self.targets.len() as u64);
        let mut prev = 0u64;
        for (i, t) in self.targets.iter().enumerate() {
            let tv = *t as u64;
            if i == 0 {
                put_varint(buf, tv);
            } else {
                put_varint(buf, tv - prev);
            }
            prev = tv;
        }
        self.rec_writer.write_all(buf)?;
        self.rec_pos += buf.len() as u64;
        self.prev_line = line;
        self.prev_byte = line_start;

        self.decl_records += 1;
        self.kinds.add(kind);
        self.cur_win.decls += 1;
        self.cur_win.kinds.add(kind);
        Ok(())
    }

    /// Finalize temp tables into the on-disk index at `path`.
    pub fn write_index(&mut self, path: &Path) -> Result<WriteSummary, IndexError> {
        let meta = self.meta.clone().ok_or(IndexError::MissingMeta)?;
        self.rec_writer.flush()?;
        self.name_writer.flush()?;
        self.expr_writer.flush()?;
        self.const_map.flush()?;
        let runs = self.entries.finish_runs()?;

        let dir_tmp = self.ws.path("names_dir.tmp");
        let meta_tmp = self.ws.path("names_meta.tmp");
        let blob_tmp = self.ws.path("names_blob.tmp");
        let rev_tmp = self.ws.path("rev.tmp");
        let merged = merge_runs(
            &runs,
            &dir_tmp,
            &meta_tmp,
            &blob_tmp,
            &rev_tmp,
            self.decl_records,
        )?;

        // Windows section: 14 little-endian u64 fields per window.
        let mut windows_buf = Vec::with_capacity(self.windows.len() * 112);
        for w in &self.windows {
            for v in [
                w.start_line,
                w.start_byte,
                w.bytes,
                w.lines,
                w.decls,
                w.expr_records,
                w.name_records,
                w.level_records,
                w.kinds.axiom,
                w.kinds.def,
                w.kinds.thm,
                w.kinds.opaque,
                w.kinds.quot,
                w.kinds.inductive,
            ] {
                windows_buf.extend_from_slice(&v.to_le_bytes());
            }
        }
        // Checkpoints section: 24 bytes each.
        let mut cp_buf = Vec::with_capacity(self.checkpoints.len() * 24);
        for cp in &self.checkpoints {
            cp_buf.extend_from_slice(&cp.rec_rel_offset.to_le_bytes());
            cp_buf.extend_from_slice(&cp.line.to_le_bytes());
            cp_buf.extend_from_slice(&cp.byte_off.to_le_bytes());
        }

        let out_path = path.to_path_buf();
        let mut out = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&out_path)?;
        out.write_all(&vec![0u8; crate::index::HEADER_RESERVE])?;

        let windows_off = out.stream_position()?;
        out.write_all(&windows_buf)?;
        let windows_len = windows_buf.len() as u64;

        let checkpoints_off = out.stream_position()?;
        out.write_all(&cp_buf)?;
        let checkpoints_len = cp_buf.len() as u64;

        let (records_off, records_len) = append_file(&mut out, &self.rec_path)?;
        let (names_dir_off, names_dir_len) = append_file(&mut out, &dir_tmp)?;
        let (names_meta_off, names_meta_len) = append_file(&mut out, &meta_tmp)?;
        let (names_blob_off, names_blob_len) = append_file(&mut out, &blob_tmp)?;
        let (rev_off, rev_len) = append_file(&mut out, &rev_tmp)?;
        if records_len != self.rec_pos {
            return Err(IndexError::BadIndex(format!(
                "records section length mismatch: copied {records_len} expected {}",
                self.rec_pos
            )));
        }
        let expected_rev = self.decl_records.saturating_mul(4);
        if rev_len < expected_rev {
            return Err(IndexError::BadIndex(format!(
                "reverse map shorter than record count: {rev_len} < {expected_rev}"
            )));
        }
        let header = IndexHeader {
            format_version: 1,
            complete_input: self.trailing_partial_bytes == 0,
            digest: self.sha.clone().finalize(),
            source_bytes: self.total_bytes,
            source_lines: self.valid_lines,
            trailing_partial_bytes: self.trailing_partial_bytes,
            decl_records: self.decl_records,
            name_records: self.name_records,
            level_records: self.level_records,
            expr_records: self.expr_records,
            meta_records: self.meta_records,
            unknown_records: self.unknown_records,
            kinds: self.kinds,
            window_bytes: self.opts.window_bytes,
            window_count: self.windows.len() as u64,
            max_line_bytes: self.max_line_bytes,
            name_entries: merged.entry_count,
            duplicate_name_entries_skipped: merged.duplicates_skipped,
            unresolved_const_refs: self.unresolved_const_refs,
            checkpoint_stride: CHECKPOINT_STRIDE,
            windows_off,
            windows_len,
            checkpoints_off,
            checkpoints_len,
            records_off,
            records_len,
            names_dir_off,
            names_dir_len,
            names_meta_off,
            names_meta_len,
            names_blob_off,
            names_blob_len,
            rev_off,
            rev_len: expected_rev,
            meta,
        };
        let hbuf = crate::index::encode_header(&header)?;
        if hbuf.len() > crate::index::HEADER_RESERVE {
            return Err(IndexError::IndexTooLarge(
                "header exceeds reserved area".into(),
            ));
        }
        out.seek(SeekFrom::Start(0))?;
        out.write_all(&hbuf)?;
        out.flush()?;
        let index_bytes = out.metadata()?.len();
        let ratio = if self.total_bytes == 0 {
            0.0
        } else {
            index_bytes as f64 / self.total_bytes as f64
        };
        Ok(WriteSummary {
            index_bytes,
            source_bytes: self.total_bytes,
            ratio,
            name_entries: merged.entry_count,
            decl_records: self.decl_records,
            duplicate_name_entries_skipped: merged.duplicates_skipped,
        })
    }

    pub fn peak_rss_bytes(&self) -> Option<u64> {
        crate::rss::peak_rss_bytes()
    }
}

fn append_file(out: &mut File, path: &Path) -> io::Result<(u64, u64)> {
    let off = out.stream_position()?;
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; 128 * 1024];
    let mut len = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        len += n as u64;
    }
    Ok((off, len))
}

fn top_level_decl_kind(value: &Json<'_>) -> Option<DeclKind> {
    match value {
        Json::Obj(fields) => {
            for (k, _) in fields {
                if let Some(kind) = DeclKind::from_key(k) {
                    return Some(kind);
                }
            }
            None
        }
        _ => None,
    }
}

fn trim_ascii_ws(mut b: &[u8]) -> &[u8] {
    while let Some((first, rest)) = b.split_first() {
        if matches!(first, b' ' | b'\t' | b'\r' | b'\n') {
            b = rest;
        } else {
            break;
        }
    }
    while let Some((last, rest)) = b.split_last() {
        if matches!(last, b' ' | b'\t' | b'\r' | b'\n') {
            b = rest;
        } else {
            break;
        }
    }
    b
}

// ---------------------------------------------------------------------------
// Convenience helpers
// ---------------------------------------------------------------------------

/// Build an index from a reader in one call. Returns stats and write summary.
pub fn build_index<R: BufRead>(
    reader: R,
    index_path: &Path,
    opts: BuildOptions,
) -> Result<(ScanStats, WriteSummary), IndexError> {
    let mut b = IndexBuilder::new(opts)?;
    let mut stats = b.feed(reader)?;
    let summary = b.write_index(index_path)?;
    stats.duplicate_name_entries_skipped = summary.duplicate_name_entries_skipped;
    Ok((stats, summary))
}

/// Scan a stream without writing an index file (still computes edges into temp files).
pub fn scan_reader<R: BufRead>(reader: R, opts: BuildOptions) -> Result<ScanStats, IndexError> {
    let mut b = IndexBuilder::new(opts)?;
    b.feed(reader)
}

// Keep sha256::hex used from the binary via the library re-export.
#[allow(dead_code)]
pub(crate) fn _unused_hex() -> String {
    sha256::hex(&[0u8; 32])
}
