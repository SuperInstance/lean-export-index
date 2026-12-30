//! `lean-export-index` — constant-memory on-disk index, positional stats and
//! checker-capacity model for lean4export 3.1.0 NDJSON streams (including
//! truncated prefixes).
//!
//! Zero external dependencies, `#![forbid(unsafe_code)]`.
//!
//! The crate deliberately does **not** reimplement the full lean4export
//! record model (no expression interning, no type-checking): it consumes the
//! stream record by record and writes only what an auditor needs to look up
//! declarations, inspect dependency edges, measure positional density and
//! predict checker capacity. Upstream `oxilean-export` already owns the full
//! NDJSON reader/writer; this crate is the bounded-memory, export-only
//! companion for environments where the whole export cannot be interned.
//!
//! # Quick start
//! ```no_run
//! use std::fs::File;
//! use std::io::BufReader;
//! use std::path::Path;
//! use lean_export_index::{build_index, BuildOptions, CapacityModel, TailProfile, predict};
//! use lean_export_index::Index;
//! # fn main() -> Result<(), lean_export_index::IndexError> {
//! let (stats, summary) = build_index(
//!     BufReader::new(File::open("export-head.ndjson")?),
//!     Path::new("export.idx"),
//!     BuildOptions::default(),
//! )?;
//! println!("{} decls, {:.2} MB/s, index {:.2}% of source", stats.decls(), stats.source_mb_per_sec, summary.ratio * 100.0);
//! let idx = Index::open(Path::new("export.idx"))?;
//! if let Some(loc) = idx.lookup("propext")? {
//!     println!("{} at line {}, {} deps", loc.name, loc.line, loc.deps);
//! }
//! let model = CapacityModel { arena_cap_exprs: 1_000_000_000, bytes_per_expr: 48, total_decls: idx.record_count(), tail: TailProfile::last_window() };
//! let est = predict(&idx.stats()?, &model)?;
//! println!("covered {:.1}%", est.covered_fraction * 100.0);
//! # Ok(()) }
//! ```

#![forbid(unsafe_code)]

pub mod capacity;
pub mod error;
pub mod index;
pub mod json;
pub mod meta;
pub mod rss;
pub mod scan;
pub mod sha256;
pub mod store;
pub mod types;
pub mod varint;

pub use capacity::{
    calibrate_arena_cap, calibrate_con_ron, cumulative_at_decls, decls_for_lines, predict,
    predict_index, CapacityEstimate, CapacityModel, ConRonCalibration, TailAnchor, TailMetrics,
    TailProfile,
};
pub use error::IndexError;
pub use index::Index;
pub use meta::Meta;
pub use scan::{build_index, scan_reader, IndexBuilder};
pub use types::*;
