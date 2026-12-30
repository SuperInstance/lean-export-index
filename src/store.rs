//! Bounded-memory disk-backed stores used during the single streaming pass.
//!
//! Nothing here keeps a whole export or prefix in memory. Variable-size
//! records are appended to temp files; a fixed-width offset table (also on
//! disk) gives random access. Reads go through a small fixed-page cache whose
//! size is set by the builder (a few MB total) and writes go through bounded
//! buffers.

use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const PAGE_SHIFT: u32 = 16;
pub const PAGE_SIZE: usize = 1 << PAGE_SHIFT;
pub const PAGE_MASK: u64 = (PAGE_SIZE as u64) - 1;

// ---------------------------------------------------------------------------
// Read-only page cache
// ---------------------------------------------------------------------------

pub struct PagedFile {
    file: File,
    slots: Vec<Vec<u8>>,
    lens: Vec<usize>,
    tags: Vec<Option<u64>>,
    lut: HashMap<u64, usize>,
    next_evict: usize,
}

impl PagedFile {
    pub fn open(path: &Path, slots: usize) -> io::Result<Self> {
        let slots = slots.max(1);
        let file = File::open(path)?;
        Ok(PagedFile {
            file,
            slots: vec![Vec::new(); slots],
            lens: vec![0; slots],
            tags: vec![None; slots],
            lut: HashMap::new(),
            next_evict: 0,
        })
    }

    fn load_page(&mut self, page_idx: u64) -> io::Result<usize> {
        if let Some(&slot) = self.lut.get(&page_idx) {
            return Ok(slot);
        }
        let slot = if self.lut.len() < self.slots.len() {
            // Find a free slot.
            let mut found = None;
            for (i, t) in self.tags.iter().enumerate() {
                if t.is_none() {
                    found = Some(i);
                    break;
                }
            }
            match found {
                Some(i) => i,
                None => {
                    let i = self.next_evict;
                    self.next_evict = (self.next_evict + 1) % self.slots.len();
                    i
                }
            }
        } else {
            let i = self.next_evict;
            self.next_evict = (self.next_evict + 1) % self.slots.len();
            if let Some(old) = self.tags[i].take() {
                self.lut.remove(&old);
            }
            i
        };
        let base = page_idx
            .checked_mul(PAGE_SIZE as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "page offset overflow"))?;
        self.file.seek(SeekFrom::Start(base))?;
        let buf = &mut self.slots[slot];
        if buf.len() != PAGE_SIZE {
            buf.resize(PAGE_SIZE, 0);
        }
        let mut total = 0usize;
        while total < PAGE_SIZE {
            let n = self.file.read(&mut buf[total..])?;
            if n == 0 {
                break;
            }
            total += n;
        }
        self.lens[slot] = total;
        self.tags[slot] = Some(page_idx);
        self.lut.insert(page_idx, slot);
        Ok(slot)
    }

    pub fn page(&mut self, page_idx: u64) -> io::Result<&[u8]> {
        let slot = self.load_page(page_idx)?;
        let len = self.lens[slot];
        Ok(&self.slots[slot][..len])
    }

    /// Copy up to `out.len()` bytes starting at `off`; returns bytes copied.
    pub fn read_span(&mut self, mut off: u64, out: &mut [u8]) -> io::Result<usize> {
        let mut done = 0usize;
        while done < out.len() {
            let page_idx = off >> PAGE_SHIFT;
            let page_off = (off & PAGE_MASK) as usize;
            let slot = self.load_page(page_idx)?;
            let plen = self.lens[slot];
            if page_off >= plen {
                break;
            }
            let avail = plen - page_off;
            let take = avail.min(out.len() - done);
            out[done..done + take].copy_from_slice(&self.slots[slot][page_off..page_off + take]);
            done += take;
            off += take as u64;
        }
        Ok(done)
    }

    /// Drop cached pages at or after `min_page` (used after a temp file grew).
    pub fn invalidate_from_page(&mut self, min_page: u64) {
        let stale: Vec<u64> = self
            .lut
            .keys()
            .copied()
            .filter(|&p| p >= min_page)
            .collect();
        for p in stale {
            if let Some(slot) = self.lut.remove(&p) {
                self.tags[slot] = None;
            }
        }
    }
}

/// Fixed-width entries (u64 or u32) stored in a sparse file keyed by id.
pub struct EntryTable {
    pager: PagedFile,
    stride: usize,
}

impl EntryTable {
    pub fn open(path: &Path, stride: usize, slots: usize) -> io::Result<Self> {
        Ok(EntryTable {
            pager: PagedFile::open(path, slots)?,
            stride,
        })
    }

    /// Returns the raw stored value; 0 means "absent".
    pub fn get_raw(&mut self, id: u64) -> io::Result<u64> {
        let mut buf = [0u8; 8];
        let off = id
            .checked_mul(self.stride as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "entry offset overflow"))?;
        let n = self.pager.read_span(off, &mut buf[..self.stride])?;
        if n < self.stride {
            return Ok(0);
        }
        Ok(match self.stride {
            8 => u64::from_le_bytes(buf),
            4 => u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as u64,
            _ => unreachable!(),
        })
    }

    /// Offset at which the value at or after `prev_len` becomes visible (for cache invalidation).
    pub fn invalidate_after_byte(&mut self, prev_len: u64) {
        let min_page = if prev_len == 0 {
            0
        } else {
            prev_len.saturating_sub(1) >> PAGE_SHIFT
        };
        self.pager.invalidate_from_page(min_page);
    }
}

// ---------------------------------------------------------------------------
// Sequential sparse writers (fixed-width slots, ids normally dense)
// ---------------------------------------------------------------------------

pub struct SparseFixedWriter {
    buf: BufWriter<File>,
    stride: u64,
    cursor: u64,
    written_len: u64,
}

impl SparseFixedWriter {
    pub fn create(path: &Path, stride: usize) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)?;
        Ok(SparseFixedWriter {
            buf: BufWriter::with_capacity(64 * 1024, file),
            stride: stride as u64,
            cursor: 0,
            written_len: 0,
        })
    }

    pub fn write_at(&mut self, id: u64, value: u64) -> io::Result<()> {
        let off = id
            .checked_mul(self.stride)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "offset overflow"))?;
        if off != self.cursor {
            self.buf.seek(SeekFrom::Start(off))?;
            self.cursor = off;
        }
        let mut bytes = [0u8; 8];
        match self.stride {
            8 => bytes = value.to_le_bytes(),
            4 => bytes[..4].copy_from_slice(&(value as u32).to_le_bytes()),
            _ => unreachable!(),
        }
        self.buf.write_all(&bytes[..self.stride as usize])?;
        self.cursor += self.stride;
        if self.cursor > self.written_len {
            self.written_len = self.cursor;
        }
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.buf.flush()
    }

    pub fn written_len(&self) -> u64 {
        self.written_len
    }

    pub fn finish(mut self) -> io::Result<()> {
        self.buf.flush()
    }
}

/// Writer for fixed-width u64 values stored in a write-back paged cache.
/// Used for the const name-id -> declaration-ordinal map, which is both
/// written and read during the pass.
pub struct WriteBackMap {
    file: File,
    pages: HashMap<u64, Vec<u8>>,
    dirty: HashMap<u64, bool>,
    order: VecDeque<u64>,
    capacity: usize,
}

impl WriteBackMap {
    pub fn create(path: &Path, capacity_pages: usize) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)?;
        Ok(WriteBackMap {
            file,
            pages: HashMap::new(),
            dirty: HashMap::new(),
            order: VecDeque::new(),
            capacity: capacity_pages.max(1),
        })
    }

    fn load(&mut self, page_idx: u64) -> io::Result<()> {
        if self.pages.contains_key(&page_idx) {
            return Ok(());
        }
        while self.pages.len() >= self.capacity {
            if let Some(old) = self.order.pop_front() {
                if let Some(data) = self.pages.remove(&old) {
                    let was_dirty = self.dirty.remove(&old).unwrap_or(false);
                    if was_dirty {
                        self.write_page(old, &data)?;
                    }
                }
            } else {
                break;
            }
        }
        let mut data = vec![0u8; PAGE_SIZE];
        let base = page_idx * PAGE_SIZE as u64;
        self.file.seek(SeekFrom::Start(base))?;
        let mut total = 0usize;
        while total < PAGE_SIZE {
            let n = self.file.read(&mut data[total..])?;
            if n == 0 {
                break;
            }
            total += n;
        }
        self.pages.insert(page_idx, data);
        self.dirty.insert(page_idx, false);
        self.order.push_back(page_idx);
        Ok(())
    }

    fn write_page(&mut self, page_idx: u64, data: &[u8]) -> io::Result<()> {
        let base = page_idx * PAGE_SIZE as u64;
        self.file.seek(SeekFrom::Start(base))?;
        self.file.write_all(data)
    }

    pub fn get(&mut self, id: u64) -> io::Result<u64> {
        let byte_off = id
            .checked_mul(8)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "map offset overflow"))?;
        let page_idx = byte_off >> PAGE_SHIFT;
        let in_page = (byte_off & PAGE_MASK) as usize;
        self.load(page_idx)?;
        let data = self.pages.get(&page_idx).unwrap();
        Ok(u64::from_le_bytes(
            data[in_page..in_page + 8].try_into().unwrap(),
        ))
    }

    pub fn set(&mut self, id: u64, value: u64) -> io::Result<()> {
        let byte_off = id
            .checked_mul(8)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "map offset overflow"))?;
        let page_idx = byte_off >> PAGE_SHIFT;
        let in_page = (byte_off & PAGE_MASK) as usize;
        self.load(page_idx)?;
        let data = self.pages.get_mut(&page_idx).unwrap();
        data[in_page..in_page + 8].copy_from_slice(&value.to_le_bytes());
        self.dirty.insert(page_idx, true);
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        let ids: Vec<u64> = self.dirty.keys().copied().collect();
        for id in ids {
            if let Some(data) = self.pages.get(&id) {
                let data = data.clone();
                self.write_page(id, &data)?;
                self.dirty.insert(id, false);
            }
        }
        self.file.flush()
    }
}

// ---------------------------------------------------------------------------
// Expression record encoding
// ---------------------------------------------------------------------------

pub const EXPR_LEAF: u8 = 0;
pub const EXPR_CONST: u8 = 1;
pub const EXPR_APP: u8 = 2;
pub const EXPR_LAM: u8 = 3;
pub const EXPR_FORALL: u8 = 4;
pub const EXPR_LETE: u8 = 5;
pub const EXPR_PROJ: u8 = 6;
pub const EXPR_MDATA: u8 = 7;

/// Compact decoded expression: direct children expr ids plus an optional
/// constant-name id (EXPR_CONST's name or EXPR_PROJ's typeName).
#[derive(Debug, Clone, Copy, Default)]
pub struct ExprNode {
    pub tag: u8,
    pub children: [u64; 3],
    pub n_children: u8,
    pub const_name: Option<u64>,
}

pub fn encode_expr(node: &ExprNode, out: &mut Vec<u8>) {
    out.clear();
    out.push(node.tag);
    match node.tag {
        EXPR_LEAF => {}
        EXPR_CONST | EXPR_MDATA => {
            if let Some(n) = node.const_name {
                crate::varint::put_varint(out, n);
            } else {
                crate::varint::put_varint(out, node.children[0]);
            }
        }
        EXPR_PROJ => {
            crate::varint::put_varint(out, node.children[0]);
            crate::varint::put_varint(out, node.const_name.unwrap_or(0));
        }
        _ => {
            for &child in &node.children[..node.n_children as usize] {
                crate::varint::put_varint(out, child);
            }
        }
    }
}

pub fn decode_expr(buf: &[u8]) -> Result<ExprNode, String> {
    if buf.is_empty() {
        return Err("empty expr record".to_string());
    }
    let tag = buf[0];
    let mut pos = 1usize;
    let mut node = ExprNode {
        tag,
        ..Default::default()
    };
    match tag {
        EXPR_LEAF => {}
        EXPR_CONST => {
            let n = crate::varint::read_varint(buf, &mut pos)?;
            node.const_name = Some(n);
        }
        EXPR_APP | EXPR_LAM | EXPR_FORALL => {
            node.children[0] = crate::varint::read_varint(buf, &mut pos)?;
            node.children[1] = crate::varint::read_varint(buf, &mut pos)?;
            node.n_children = 2;
        }
        EXPR_LETE => {
            node.children[0] = crate::varint::read_varint(buf, &mut pos)?;
            node.children[1] = crate::varint::read_varint(buf, &mut pos)?;
            node.children[2] = crate::varint::read_varint(buf, &mut pos)?;
            node.n_children = 3;
        }
        EXPR_PROJ => {
            node.children[0] = crate::varint::read_varint(buf, &mut pos)?;
            node.const_name = Some(crate::varint::read_varint(buf, &mut pos)?);
            node.n_children = 1;
        }
        EXPR_MDATA => {
            node.children[0] = crate::varint::read_varint(buf, &mut pos)?;
            node.n_children = 1;
        }
        other => return Err(format!("unknown expr tag {other}")),
    }
    Ok(node)
}

/// Writer for the compact expression table: page-aligned records so every
/// record is decoded from within a single cached page.
pub struct ExprWriter {
    data: BufWriter<File>,
    offsets: SparseFixedWriter,
    pos: u64,
    flushed_len: u64,
    flushed_off_len: u64,
    scratch: Vec<u8>,
}

impl ExprWriter {
    pub fn create(data_path: &Path, off_path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(data_path)?;
        Ok(ExprWriter {
            data: BufWriter::with_capacity(128 * 1024, file),
            offsets: SparseFixedWriter::create(off_path, 8)?,
            pos: 0,
            flushed_len: 0,
            flushed_off_len: 0,
            scratch: Vec::with_capacity(64),
        })
    }

    pub fn append(&mut self, id: u64, node: &ExprNode) -> io::Result<()> {
        encode_expr(node, &mut self.scratch);
        if self.scratch.len() > 255 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "encoded expr record too large",
            ));
        }
        let in_page = (self.pos & PAGE_MASK) as usize;
        if in_page + self.scratch.len() > PAGE_SIZE {
            let pad = PAGE_SIZE - in_page;
            let zeros = [0u8; 256];
            let mut left = pad;
            while left > 0 {
                let n = left.min(zeros.len());
                self.data.write_all(&zeros[..n])?;
                left -= n;
            }
            self.pos += pad as u64;
        }
        self.offsets.write_at(id, self.pos + 1)?;
        self.data.write_all(&self.scratch)?;
        self.pos += self.scratch.len() as u64;
        Ok(())
    }

    /// Flush and return the now-visible (data_len, offsets_len).
    pub fn flush(&mut self) -> io::Result<(u64, u64)> {
        self.data.flush()?;
        self.offsets.flush()?;
        self.flushed_len = self.pos;
        self.flushed_off_len = self.offsets.written_len();
        Ok((self.flushed_len, self.flushed_off_len))
    }

    pub fn flushed_lens(&self) -> (u64, u64) {
        (self.flushed_len, self.flushed_off_len)
    }

    pub fn data_len(&self) -> u64 {
        self.pos
    }

    pub fn finish(mut self) -> io::Result<(u64, u64)> {
        self.data.flush()?;
        let data_len = self.pos;
        let off_len = self.offsets.written_len();
        self.offsets.finish()?;
        Ok((data_len, off_len))
    }

    pub fn offsets_written_len(&self) -> u64 {
        self.offsets.written_len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expr_roundtrip() {
        let cases = [
            ExprNode {
                tag: EXPR_LEAF,
                ..Default::default()
            },
            ExprNode {
                tag: EXPR_CONST,
                const_name: Some(123456),
                ..Default::default()
            },
            ExprNode {
                tag: EXPR_APP,
                children: [3, 4, 0],
                n_children: 2,
                ..Default::default()
            },
            ExprNode {
                tag: EXPR_LETE,
                children: [1, 2, 3],
                n_children: 3,
                ..Default::default()
            },
            ExprNode {
                tag: EXPR_PROJ,
                children: [9, 0, 0],
                n_children: 1,
                const_name: Some(77),
            },
            ExprNode {
                tag: EXPR_MDATA,
                children: [5, 0, 0],
                n_children: 1,
                ..Default::default()
            },
        ];
        for c in cases {
            let mut buf = Vec::new();
            encode_expr(&c, &mut buf);
            let d = decode_expr(&buf).unwrap();
            assert_eq!(d.tag, c.tag);
            assert_eq!(d.const_name, c.const_name);
            assert_eq!(d.n_children, c.n_children);
            for i in 0..c.n_children as usize {
                assert_eq!(d.children[i], c.children[i]);
            }
        }
    }
}
