//! On-disk index format: magic + version + SHA-256 digest, sorted name
//! table, varint-delta records with checkpoints, edges and windows.

use std::fs::{File, OpenOptions};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::error::IndexError;
use crate::meta::{parse_version, Meta};
use crate::sha256;
use crate::types::*;

pub const MAGIC: &[u8; 8] = b"LEXPIDX\0";
pub const INDEX_FORMAT_VERSION: u16 = 1;
pub const HEADER_RESERVE: usize = 2048;

pub fn encode_header(h: &IndexHeader) -> Result<Vec<u8>, IndexError> {
    let mut out = Vec::with_capacity(512);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&h.format_version.to_le_bytes());
    let flags: u16 = if h.complete_input { 1 } else { 0 };
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&h.digest);
    for v in [
        h.source_bytes,
        h.source_lines,
        h.trailing_partial_bytes,
        h.decl_records,
        h.name_records,
        h.level_records,
        h.expr_records,
        h.meta_records,
        h.unknown_records,
        h.kinds.axiom,
        h.kinds.def,
        h.kinds.thm,
        h.kinds.opaque,
        h.kinds.quot,
        h.kinds.inductive,
        h.window_bytes,
        h.window_count,
        h.max_line_bytes,
        h.name_entries,
        h.duplicate_name_entries_skipped,
        h.unresolved_const_refs,
    ] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&h.checkpoint_stride.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for v in [
        h.windows_off,
        h.windows_len,
        h.checkpoints_off,
        h.checkpoints_len,
        h.records_off,
        h.records_len,
        h.names_dir_off,
        h.names_dir_len,
        h.names_meta_off,
        h.names_meta_len,
        h.names_blob_off,
        h.names_blob_len,
        h.rev_off,
        h.rev_len,
    ] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for s in [
        &h.meta.exporter_name,
        &h.meta.exporter_version,
        &h.meta.format_version,
        &h.meta.lean_version,
        &h.meta.lean_githash,
    ] {
        let bytes = s.as_bytes();
        let len = u32::try_from(bytes.len())
            .map_err(|_| IndexError::IndexTooLarge("header string too long".into()))?;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(bytes);
    }
    out.push(if h.meta.schema_exact { 1 } else { 0 });
    Ok(out)
}

struct Cur<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cur<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], IndexError> {
        if self.pos + n > self.buf.len() {
            return Err(IndexError::BadIndex("header truncated".into()));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, IndexError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, IndexError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, IndexError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, IndexError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn string(&mut self) -> Result<String, IndexError> {
        let len = self.u32()? as usize;
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec())
            .map_err(|_| IndexError::BadIndex("header string is not UTF-8".into()))
    }
}

pub fn decode_header(buf: &[u8]) -> Result<IndexHeader, IndexError> {
    let mut c = Cur { buf, pos: 0 };
    let magic = c.take(8)?;
    if magic != MAGIC {
        return Err(IndexError::BadIndex(
            "bad magic (not a lean-export-index file)".into(),
        ));
    }
    let format_version = c.u16()?;
    if format_version != INDEX_FORMAT_VERSION {
        return Err(IndexError::BadIndex(format!(
            "unsupported index format version {format_version} (expected {INDEX_FORMAT_VERSION})"
        )));
    }
    let flags = c.u16()?;
    let digest: [u8; 32] = c.take(32)?.try_into().unwrap();
    let source_bytes = c.u64()?;
    let source_lines = c.u64()?;
    let trailing_partial_bytes = c.u64()?;
    let decl_records = c.u64()?;
    let name_records = c.u64()?;
    let level_records = c.u64()?;
    let expr_records = c.u64()?;
    let meta_records = c.u64()?;
    let unknown_records = c.u64()?;
    let kinds = KindCounts {
        axiom: c.u64()?,
        def: c.u64()?,
        thm: c.u64()?,
        opaque: c.u64()?,
        quot: c.u64()?,
        inductive: c.u64()?,
    };
    let window_bytes = c.u64()?;
    let window_count = c.u64()?;
    let max_line_bytes = c.u64()?;
    let name_entries = c.u64()?;
    let duplicate_name_entries_skipped = c.u64()?;
    let unresolved_const_refs = c.u64()?;
    let checkpoint_stride = c.u32()?;
    let _reserved = c.u32()?;
    let windows_off = c.u64()?;
    let windows_len = c.u64()?;
    let checkpoints_off = c.u64()?;
    let checkpoints_len = c.u64()?;
    let records_off = c.u64()?;
    let records_len = c.u64()?;
    let names_dir_off = c.u64()?;
    let names_dir_len = c.u64()?;
    let names_meta_off = c.u64()?;
    let names_meta_len = c.u64()?;
    let names_blob_off = c.u64()?;
    let names_blob_len = c.u64()?;
    let rev_off = c.u64()?;
    let rev_len = c.u64()?;
    let exporter_name = c.string()?;
    let exporter_version = c.string()?;
    let format_version_str = c.string()?;
    let lean_version = c.string()?;
    let lean_githash = c.string()?;
    let schema_exact = c.u8()? != 0;
    let (major, minor, patch) = parse_version(&format_version_str)
        .map_err(|e| IndexError::BadIndex(format!("stored meta format version invalid: {e}")))?;
    let meta = Meta {
        exporter_name,
        exporter_version,
        format_version: format_version_str,
        format_major: major,
        format_minor: minor,
        format_patch: patch,
        lean_version,
        lean_githash,
        schema_exact,
    };
    Ok(IndexHeader {
        format_version,
        complete_input: flags & 1 != 0,
        digest,
        source_bytes,
        source_lines,
        trailing_partial_bytes,
        decl_records,
        name_records,
        level_records,
        expr_records,
        meta_records,
        unknown_records,
        kinds,
        window_bytes,
        window_count,
        max_line_bytes,
        name_entries,
        duplicate_name_entries_skipped,
        unresolved_const_refs,
        checkpoint_stride,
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
        rev_len,
        meta,
    })
}

pub struct Index {
    path: PathBuf,
    file: Mutex<File>,
    header: IndexHeader,
}

impl std::fmt::Debug for Index {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Index")
            .field("path", &self.path)
            .field("decl_records", &self.header.decl_records)
            .field("name_entries", &self.header.name_entries)
            .field("source_bytes", &self.header.source_bytes)
            .finish()
    }
}

impl Index {
    pub fn open(path: &Path) -> Result<Index, IndexError> {
        let mut file = OpenOptions::new().read(true).open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < HEADER_RESERVE as u64 {
            return Err(IndexError::BadIndex(
                "file shorter than header reserve".into(),
            ));
        }
        let mut hbuf = vec![0u8; HEADER_RESERVE];
        file.seek(SeekFrom::Start(0))?;
        file.read_exact(&mut hbuf)?;
        let header = decode_header(&hbuf)?;
        validate_header(&header, file_len)?;
        Ok(Index {
            path: path.to_path_buf(),
            file: Mutex::new(file),
            header,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn header(&self) -> &IndexHeader {
        &self.header
    }

    pub fn meta(&self) -> &Meta {
        &self.header.meta
    }

    pub fn digest(&self) -> [u8; 32] {
        self.header.digest
    }

    pub fn digest_hex(&self) -> String {
        sha256::hex(&self.header.digest)
    }

    pub fn record_count(&self) -> u64 {
        self.header.decl_records
    }

    pub fn name_entry_count(&self) -> u64 {
        self.header.name_entries
    }

    /// Read all positional windows from the index.
    pub fn windows(&self) -> Result<Vec<WindowStats>, IndexError> {
        let h = &self.header;
        let mut f = self.file.lock().unwrap();
        let mut buf = vec![0u8; h.windows_len as usize];
        read_exact_at(&mut f, h.windows_off, &mut buf)?;
        let n = h.window_count as usize;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let b = &buf[i * 112..(i + 1) * 112];
            let g = |k: usize| u64::from_le_bytes(b[k * 8..k * 8 + 8].try_into().unwrap());
            out.push(WindowStats {
                index: i as u32,
                start_line: g(0),
                start_byte: g(1),
                bytes: g(2),
                lines: g(3),
                decls: g(4),
                expr_records: g(5),
                name_records: g(6),
                level_records: g(7),
                kinds: KindCounts {
                    axiom: g(8),
                    def: g(9),
                    thm: g(10),
                    opaque: g(11),
                    quot: g(12),
                    inductive: g(13),
                },
            });
        }
        Ok(out)
    }

    pub fn stats(&self) -> Result<PositionalStats, IndexError> {
        let h = &self.header;
        Ok(PositionalStats {
            bytes: h.source_bytes,
            lines: h.source_lines,
            decls: h.decl_records,
            kinds: h.kinds,
            name_records: h.name_records,
            level_records: h.level_records,
            expr_records: h.expr_records,
            meta_records: h.meta_records,
            windows: self.windows()?,
        })
    }

    pub fn lookup(&self, name: &str) -> Result<Option<DeclLoc>, IndexError> {
        let h = &self.header;
        let mut f = self.file.lock().unwrap();
        let count = h.name_entries;
        let query = name.as_bytes();
        let mut lo: u64 = 0;
        let mut hi: u64 = count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let nm = name_at(&mut f, h, mid)?;
            match nm.as_bytes().cmp(query) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    return self.decl_loc_for_entry(&mut f, h, name, mid, nm).map(Some);
                }
            }
        }
        Ok(None)
    }

    fn decl_loc_for_entry(
        &self,
        f: &mut File,
        h: &IndexHeader,
        lookup_name: &str,
        idx: u64,
        lookup_name_owned: String,
    ) -> Result<DeclLoc, IndexError> {
        let mut meta = [0u8; 6];
        read_exact_at(f, h.names_meta_off + idx * 6, &mut meta)?;
        let record = u32::from_le_bytes([meta[0], meta[1], meta[2], meta[3]]);
        let kind = DeclKind::from_u8(meta[4])
            .ok_or_else(|| IndexError::BadIndex("invalid declaration kind in name entry".into()))?;
        let role = NameRole::from_u8(meta[5])
            .ok_or_else(|| IndexError::BadIndex("invalid role in name entry".into()))?;
        if (record as u64) >= h.decl_records {
            return Err(IndexError::BadIndex(
                "name entry points past declaration table".into(),
            ));
        }
        let mut revb = [0u8; 4];
        read_exact_at(f, h.rev_off + record as u64 * 4, &mut revb)?;
        let primary_idx = u32::from_le_bytes(revb) as u64;
        if primary_idx >= h.name_entries {
            return Err(IndexError::BadIndex(
                "primary name entry out of range".into(),
            ));
        }
        let primary_name = name_at(f, h, primary_idx)?;
        let info = decode_record_at(f, h, record)?;
        let _ = lookup_name;
        Ok(DeclLoc {
            name: primary_name,
            lookup_name: lookup_name_owned,
            record,
            kind,
            role,
            line: info.line,
            byte_off: info.byte_off,
            byte_len: info.byte_len,
            type_expr: info.type_expr,
            value_expr: info.value_expr,
            deps: info.edges.len() as u32,
            edges: info.edges,
        })
    }

    /// Look up a declaration record by its 0-based source-order ordinal.
    pub fn record(&self, ordinal: u32) -> Result<RecordInfo, IndexError> {
        if (ordinal as u64) >= self.header.decl_records {
            return Err(IndexError::BadIndex(format!(
                "record ordinal {ordinal} out of range"
            )));
        }
        let mut f = self.file.lock().unwrap();
        decode_record_at(&mut f, &self.header, ordinal)
    }

    pub fn edges_of(&self, ordinal: u32) -> Result<Vec<u32>, IndexError> {
        Ok(self.record(ordinal)?.edges)
    }

    pub fn primary_name(&self, ordinal: u32) -> Result<String, IndexError> {
        if (ordinal as u64) >= self.header.decl_records {
            return Err(IndexError::BadIndex(format!(
                "record ordinal {ordinal} out of range"
            )));
        }
        let mut f = self.file.lock().unwrap();
        let h = &self.header;
        let mut revb = [0u8; 4];
        read_exact_at(&mut f, h.rev_off + ordinal as u64 * 4, &mut revb)?;
        let idx = u32::from_le_bytes(revb) as u64;
        if idx >= h.name_entries {
            return Err(IndexError::BadIndex(
                "primary name entry out of range".into(),
            ));
        }
        name_at(&mut f, h, idx)
    }

    /// Enumerate all name entries in sorted order (name, record, kind, role).
    pub fn name_entries(&self) -> Result<Vec<(String, u32, DeclKind, NameRole)>, IndexError> {
        let h = &self.header;
        let mut f = self.file.lock().unwrap();
        let mut out = Vec::new();
        for i in 0..h.name_entries {
            let nm = name_at(&mut f, h, i)?;
            let mut meta = [0u8; 6];
            read_exact_at(&mut f, h.names_meta_off + i * 6, &mut meta)?;
            let record = u32::from_le_bytes([meta[0], meta[1], meta[2], meta[3]]);
            let kind = DeclKind::from_u8(meta[4])
                .ok_or_else(|| IndexError::BadIndex("invalid kind".into()))?;
            let role = NameRole::from_u8(meta[5])
                .ok_or_else(|| IndexError::BadIndex("invalid role".into()))?;
            out.push((nm, record, kind, role));
        }
        Ok(out)
    }
}

fn validate_header(h: &IndexHeader, file_len: u64) -> Result<(), IndexError> {
    if h.checkpoint_stride == 0 {
        return Err(IndexError::BadIndex("checkpoint stride is zero".into()));
    }
    // All length multiplications below use checked arithmetic: a hostile header
    // can store u64::MAX counts whose products overflow (debug panics / release
    // wraps), so overflow must map to BadIndex instead of a panic.
    let names_dir_len = h
        .name_entries
        .checked_add(1)
        .and_then(|x| x.checked_mul(4))
        .ok_or_else(|| IndexError::BadIndex("names offset directory length overflows".into()))?;
    if h.names_dir_len != names_dir_len {
        return Err(IndexError::BadIndex(
            "names offset directory length mismatch".into(),
        ));
    }
    let names_meta_len = h
        .name_entries
        .checked_mul(6)
        .ok_or_else(|| IndexError::BadIndex("names meta length overflows".into()))?;
    if h.names_meta_len != names_meta_len {
        return Err(IndexError::BadIndex("names meta length mismatch".into()));
    }
    let rev_len = h
        .decl_records
        .checked_mul(4)
        .ok_or_else(|| IndexError::BadIndex("reverse map length overflows".into()))?;
    if h.rev_len != rev_len {
        return Err(IndexError::BadIndex("reverse map length mismatch".into()));
    }
    let windows_len = h
        .window_count
        .checked_mul(112)
        .ok_or_else(|| IndexError::BadIndex("windows length overflows".into()))?;
    if h.windows_len != windows_len {
        return Err(IndexError::BadIndex("windows length mismatch".into()));
    }
    let cp_count = h.decl_records.div_ceil(h.checkpoint_stride as u64);
    let checkpoints_len = cp_count
        .checked_mul(24)
        .ok_or_else(|| IndexError::BadIndex("checkpoints length overflows".into()))?;
    if h.checkpoints_len != checkpoints_len {
        return Err(IndexError::BadIndex("checkpoints length mismatch".into()));
    }
    // Sections are laid out contiguously after the 2048-byte header reserve, in
    // the order they are written. Reject any section that starts inside the
    // header reserve or overlaps/rewinds a previous section; such a header would
    // make `stats --windows` and lookups read garbage (e.g. window bytes from
    // the header itself).
    let sections = [
        ("windows", h.windows_off, h.windows_len),
        ("checkpoints", h.checkpoints_off, h.checkpoints_len),
        ("records", h.records_off, h.records_len),
        ("names_dir", h.names_dir_off, h.names_dir_len),
        ("names_meta", h.names_meta_off, h.names_meta_len),
        ("names_blob", h.names_blob_off, h.names_blob_len),
        ("rev", h.rev_off, h.rev_len),
    ];
    let reserve = HEADER_RESERVE as u64;
    let mut prev_end = reserve;
    for (name, off, len) in sections {
        if off < reserve {
            return Err(IndexError::BadIndex(format!(
                "{name} section starts inside the header reserve (offset {off} < {reserve})"
            )));
        }
        if off < prev_end {
            return Err(IndexError::BadIndex(format!(
                "{name} section overlaps a previous section (offset {off} < previous end {prev_end})"
            )));
        }
        let end = off
            .checked_add(len)
            .ok_or_else(|| IndexError::BadIndex(format!("{name} section overflows")))?;
        if end > file_len {
            return Err(IndexError::BadIndex(format!(
                "{name} section extends past end of file"
            )));
        }
        prev_end = end;
    }
    Ok(())
}

fn read_exact_at(f: &mut File, off: u64, buf: &mut [u8]) -> Result<(), IndexError> {
    f.seek(SeekFrom::Start(off))?;
    f.read_exact(buf)?;
    Ok(())
}

fn name_at(f: &mut File, h: &IndexHeader, idx: u64) -> Result<String, IndexError> {
    if idx >= h.name_entries {
        return Err(IndexError::BadIndex("name entry index out of range".into()));
    }
    let mut b = [0u8; 4];
    read_exact_at(f, h.names_dir_off + idx * 4, &mut b)?;
    let start = u32::from_le_bytes(b) as u64;
    read_exact_at(f, h.names_dir_off + (idx + 1) * 4, &mut b)?;
    let end = u32::from_le_bytes(b) as u64;
    if end < start || end > h.names_blob_len {
        return Err(IndexError::BadIndex("name offsets out of range".into()));
    }
    let mut buf = vec![0u8; (end - start) as usize];
    read_exact_at(f, h.names_blob_off + start, &mut buf)?;
    String::from_utf8(buf).map_err(|_| IndexError::BadIndex("name is not UTF-8".into()))
}

fn read_varint_io<R: Read>(r: &mut R) -> Result<u64, IndexError> {
    let mut result: u64 = 0;
    let mut shift = 0u32;
    let mut b = [0u8; 1];
    loop {
        r.read_exact(&mut b)?;
        if shift >= 64 {
            return Err(IndexError::BadIndex("varint overflow in record".into()));
        }
        let low = (b[0] & 0x7f) as u64;
        if shift == 63 && low > 1 {
            return Err(IndexError::BadIndex("varint overflow in record".into()));
        }
        result |= low << shift;
        if b[0] & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
    }
}

fn opt_from_raw(raw: u64) -> Option<u64> {
    if raw == 0 {
        None
    } else {
        Some(raw - 1)
    }
}

fn decode_record_at(f: &mut File, h: &IndexHeader, ordinal: u32) -> Result<RecordInfo, IndexError> {
    let stride = h.checkpoint_stride as u64;
    let cp_idx = ordinal as u64 / stride;
    let block_start = cp_idx * stride;
    let mut cp = [0u8; 24];
    read_exact_at(f, h.checkpoints_off + cp_idx * 24, &mut cp)?;
    let rec_rel = u64::from_le_bytes(cp[0..8].try_into().unwrap());
    let cp_line = u64::from_le_bytes(cp[8..16].try_into().unwrap());
    let cp_byte = u64::from_le_bytes(cp[16..24].try_into().unwrap());
    let sec_end = h.records_off + h.records_len;
    if h.records_off + rec_rel >= sec_end {
        return Err(IndexError::BadIndex(
            "checkpoint offset past records section".into(),
        ));
    }
    f.seek(SeekFrom::Start(h.records_off + rec_rel))?;
    let mut cur_line = cp_line;
    let mut cur_byte = cp_byte;
    {
        let mut br = BufReader::with_capacity(4096, &mut *f);
        let mut j = block_start;
        loop {
            let mut kb = [0u8; 1];
            br.read_exact(&mut kb)?;
            let kind = DeclKind::from_u8(kb[0])
                .ok_or_else(|| IndexError::BadIndex("invalid decl kind in record".into()))?;
            let type_raw = read_varint_io(&mut br)?;
            let value_raw = read_varint_io(&mut br)?;
            let dl = read_varint_io(&mut br)?;
            let db = read_varint_io(&mut br)?;
            let byte_len = read_varint_io(&mut br)?;
            let edge_count = read_varint_io(&mut br)?;
            cur_line = cur_line
                .checked_add(dl)
                .ok_or_else(|| IndexError::BadIndex("line delta overflow".into()))?;
            cur_byte = cur_byte
                .checked_add(db)
                .ok_or_else(|| IndexError::BadIndex("byte delta overflow".into()))?;
            let mut edges = Vec::with_capacity(edge_count.min(1024) as usize);
            let mut prev: u64 = 0;
            for k in 0..edge_count {
                let d = read_varint_io(&mut br)?;
                let target = if k == 0 {
                    d
                } else {
                    prev.checked_add(d)
                        .ok_or_else(|| IndexError::BadIndex("edge delta overflow".into()))?
                };
                if target > u32::MAX as u64 {
                    return Err(IndexError::BadIndex("edge target exceeds u32".into()));
                }
                edges.push(target as u32);
                prev = target;
            }
            if j == ordinal as u64 {
                return Ok(RecordInfo {
                    ordinal,
                    kind,
                    line: cur_line,
                    byte_off: cur_byte,
                    byte_len,
                    type_expr: opt_from_raw(type_raw),
                    value_expr: opt_from_raw(value_raw),
                    edges,
                });
            }
            j += 1;
            if j > ordinal as u64 {
                return Err(IndexError::BadIndex(
                    "record decode overshot ordinal".into(),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_roundtrip() {
        let meta = Meta {
            exporter_name: "lean4export".into(),
            exporter_version: "3.1.0".into(),
            format_version: "3.1.0".into(),
            format_major: 3,
            format_minor: 1,
            format_patch: 0,
            lean_version: "4.34.1".into(),
            lean_githash: "5045d0056413266e57c625dcd7c365b10e377c52".into(),
            schema_exact: true,
        };
        let h = IndexHeader {
            format_version: INDEX_FORMAT_VERSION,
            complete_input: true,
            digest: [7u8; 32],
            source_bytes: 123,
            source_lines: 45,
            trailing_partial_bytes: 0,
            decl_records: 6,
            name_records: 10,
            level_records: 1,
            expr_records: 20,
            meta_records: 1,
            unknown_records: 0,
            kinds: KindCounts {
                axiom: 1,
                def: 1,
                thm: 1,
                opaque: 1,
                quot: 1,
                inductive: 1,
            },
            window_bytes: 1 << 20,
            window_count: 1,
            max_line_bytes: 500,
            name_entries: 9,
            duplicate_name_entries_skipped: 0,
            unresolved_const_refs: 0,
            checkpoint_stride: 32,
            windows_off: 2048,
            windows_len: 112,
            checkpoints_off: 2160,
            checkpoints_len: 24,
            records_off: 2184,
            records_len: 100,
            names_dir_off: 2284,
            names_dir_len: 40,
            names_meta_off: 2324,
            names_meta_len: 54,
            names_blob_off: 2378,
            names_blob_len: 80,
            rev_off: 2458,
            rev_len: 24,
            meta,
        };
        let enc = encode_header(&h).unwrap();
        assert!(enc.len() <= HEADER_RESERVE);
        let mut padded = vec![0u8; HEADER_RESERVE];
        padded[..enc.len()].copy_from_slice(&enc);
        let dec = decode_header(&padded).unwrap();
        assert_eq!(dec, h);
    }
}
