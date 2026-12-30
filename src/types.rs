//! Shared public data types for scan results, index entries and capacity
//! modelling.

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DeclKind {
    Axiom = 1,
    Def = 2,
    Thm = 3,
    Opaque = 4,
    Quot = 5,
    Inductive = 6,
}

impl DeclKind {
    pub const ALL: [DeclKind; 6] = [
        DeclKind::Axiom,
        DeclKind::Def,
        DeclKind::Thm,
        DeclKind::Opaque,
        DeclKind::Quot,
        DeclKind::Inductive,
    ];

    pub fn from_u8(v: u8) -> Option<DeclKind> {
        match v {
            1 => Some(DeclKind::Axiom),
            2 => Some(DeclKind::Def),
            3 => Some(DeclKind::Thm),
            4 => Some(DeclKind::Opaque),
            5 => Some(DeclKind::Quot),
            6 => Some(DeclKind::Inductive),
            _ => None,
        }
    }

    pub fn from_key(key: &str) -> Option<DeclKind> {
        match key {
            "axiom" => Some(DeclKind::Axiom),
            "def" => Some(DeclKind::Def),
            "thm" => Some(DeclKind::Thm),
            "opaque" => Some(DeclKind::Opaque),
            "quot" => Some(DeclKind::Quot),
            "inductive" => Some(DeclKind::Inductive),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            DeclKind::Axiom => "axiom",
            DeclKind::Def => "def",
            DeclKind::Thm => "thm",
            DeclKind::Opaque => "opaque",
            DeclKind::Quot => "quot",
            DeclKind::Inductive => "inductive",
        }
    }
}

/// Role of a lookup name inside a declaration record. Inductive records are
/// one record in the source stream but declare a group of constants (types,
/// constructors, recursors); every one of those names resolves to the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NameRole {
    Primary = 0,
    InductiveType = 1,
    Constructor = 2,
    Recursor = 3,
}

impl NameRole {
    pub fn from_u8(v: u8) -> Option<NameRole> {
        match v {
            0 => Some(NameRole::Primary),
            1 => Some(NameRole::InductiveType),
            2 => Some(NameRole::Constructor),
            3 => Some(NameRole::Recursor),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            NameRole::Primary => "primary",
            NameRole::InductiveType => "inductive-type",
            NameRole::Constructor => "constructor",
            NameRole::Recursor => "recursor",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KindCounts {
    pub axiom: u64,
    pub def: u64,
    pub thm: u64,
    pub opaque: u64,
    pub quot: u64,
    pub inductive: u64,
}

impl KindCounts {
    pub fn add(&mut self, kind: DeclKind) {
        match kind {
            DeclKind::Axiom => self.axiom += 1,
            DeclKind::Def => self.def += 1,
            DeclKind::Thm => self.thm += 1,
            DeclKind::Opaque => self.opaque += 1,
            DeclKind::Quot => self.quot += 1,
            DeclKind::Inductive => self.inductive += 1,
        }
    }

    pub fn get(&self, kind: DeclKind) -> u64 {
        match kind {
            DeclKind::Axiom => self.axiom,
            DeclKind::Def => self.def,
            DeclKind::Thm => self.thm,
            DeclKind::Opaque => self.opaque,
            DeclKind::Quot => self.quot,
            DeclKind::Inductive => self.inductive,
        }
    }

    pub fn total(&self) -> u64 {
        self.axiom + self.def + self.thm + self.opaque + self.quot + self.inductive
    }
}

/// Stats for one byte window of the uncompressed stream. Windows close at
/// line boundaries once at least `window_bytes` raw bytes were consumed.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowStats {
    pub index: u32,
    pub start_line: u64,
    pub start_byte: u64,
    pub bytes: u64,
    pub lines: u64,
    pub decls: u64,
    pub expr_records: u64,
    pub name_records: u64,
    pub level_records: u64,
    pub kinds: KindCounts,
}

impl WindowStats {
    pub fn lines_per_decl(&self) -> Option<f64> {
        if self.decls == 0 {
            None
        } else {
            Some(self.lines as f64 / self.decls as f64)
        }
    }

    pub fn exprs_per_decl(&self) -> Option<f64> {
        if self.decls == 0 {
            None
        } else {
            Some(self.expr_records as f64 / self.decls as f64)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PositionalStats {
    pub bytes: u64,
    pub lines: u64,
    pub decls: u64,
    pub kinds: KindCounts,
    pub name_records: u64,
    pub level_records: u64,
    pub expr_records: u64,
    pub meta_records: u64,
    pub windows: Vec<WindowStats>,
}

impl PositionalStats {
    pub fn lines_per_decl(&self) -> Option<f64> {
        if self.decls == 0 {
            None
        } else {
            Some(self.lines as f64 / self.decls as f64)
        }
    }

    pub fn expr_records_per_decl(&self) -> Option<f64> {
        if self.decls == 0 {
            None
        } else {
            Some(self.expr_records as f64 / self.decls as f64)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScanStats {
    pub positional: PositionalStats,
    pub window_bytes: u64,
    pub trailing_partial_bytes: u64,
    pub complete_input: bool,
    pub max_line_bytes: u64,
    pub unknown_records: u64,
    pub unresolved_const_refs: u64,
    pub duplicate_name_entries_skipped: u64,
    pub elapsed_secs: f64,
    pub source_mb_per_sec: f64,
    pub peak_rss_bytes: Option<u64>,
}

impl ScanStats {
    pub fn bytes(&self) -> u64 {
        self.positional.bytes
    }
    pub fn lines(&self) -> u64 {
        self.positional.lines
    }
    pub fn decls(&self) -> u64 {
        self.positional.decls
    }
    pub fn kinds(&self) -> KindCounts {
        self.positional.kinds
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordInfo {
    pub ordinal: u32,
    pub kind: DeclKind,
    pub line: u64,
    pub byte_off: u64,
    pub byte_len: u64,
    pub type_expr: Option<u64>,
    pub value_expr: Option<u64>,
    /// Target declaration ordinals, sorted ascending, excluding self.
    pub edges: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclLoc {
    /// Canonical (primary) name of the declaration record.
    pub name: String,
    /// The name that was looked up (may be a constructor/recursor/alias name).
    pub lookup_name: String,
    /// Source-order ordinal of the declaration record (0-based).
    pub record: u32,
    pub kind: DeclKind,
    pub role: NameRole,
    pub line: u64,
    pub byte_off: u64,
    pub byte_len: u64,
    pub type_expr: Option<u64>,
    pub value_expr: Option<u64>,
    /// Number of dependency edges (equals `edges.len()`).
    pub deps: u32,
    /// Target declaration ordinals (sorted ascending, excluding self).
    pub edges: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexHeader {
    pub format_version: u16,
    pub complete_input: bool,
    pub digest: [u8; 32],
    pub source_bytes: u64,
    pub source_lines: u64,
    pub trailing_partial_bytes: u64,
    pub decl_records: u64,
    pub name_records: u64,
    pub level_records: u64,
    pub expr_records: u64,
    pub meta_records: u64,
    pub unknown_records: u64,
    pub kinds: KindCounts,
    pub window_bytes: u64,
    pub window_count: u64,
    pub max_line_bytes: u64,
    pub name_entries: u64,
    pub duplicate_name_entries_skipped: u64,
    pub unresolved_const_refs: u64,
    pub checkpoint_stride: u32,
    pub windows_off: u64,
    pub windows_len: u64,
    pub checkpoints_off: u64,
    pub checkpoints_len: u64,
    pub records_off: u64,
    pub records_len: u64,
    pub names_dir_off: u64,
    pub names_dir_len: u64,
    pub names_meta_off: u64,
    pub names_meta_len: u64,
    pub names_blob_off: u64,
    pub names_blob_len: u64,
    pub rev_off: u64,
    pub rev_len: u64,
    pub meta: crate::meta::Meta,
}

#[derive(Debug, Clone)]
pub struct BuildOptions {
    /// Window size in uncompressed bytes (default 1 MiB).
    pub window_bytes: u64,
    /// Directory for temporary spill files (default: system temp dir).
    pub tmp_dir: Option<PathBuf>,
    /// In-memory budget for one external-sort chunk of name entries.
    pub entry_chunk_bytes: usize,
    /// 64 KiB pages cached for the expression data file.
    pub expr_data_cache_pages: usize,
    /// 64 KiB pages cached for the expression offset table.
    pub expr_off_cache_pages: usize,
    /// 64 KiB write-back pages for the const-name -> record map.
    pub const_map_cache_pages: usize,
    /// Soft cap for the name-component cache in bytes.
    pub name_cache_bytes: usize,
}

impl Default for BuildOptions {
    fn default() -> Self {
        BuildOptions {
            window_bytes: 1 << 20,
            tmp_dir: None,
            entry_chunk_bytes: 4 << 20,
            expr_data_cache_pages: 128,
            expr_off_cache_pages: 32,
            const_map_cache_pages: 32,
            name_cache_bytes: 4 << 20,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WriteSummary {
    pub index_bytes: u64,
    pub source_bytes: u64,
    pub ratio: f64,
    pub name_entries: u64,
    pub decl_records: u64,
    pub duplicate_name_entries_skipped: u64,
}
