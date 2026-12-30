# lean-export-index

Constant-memory, single-pass, on-disk **index + positional stats + checker-capacity model** for
[`lean4export`](https://github.com/leanprover/lean4export) **format 3.1.0** NDJSON streams (including truncated
prefixes). Zero external dependencies, `#![forbid(unsafe_code)]`, Rust 2021 (declared `rust-version = "1.73"` floor; built and tested with rustc/cargo 1.99.1).

This crate is a library plus a small CLI. Measured evidence against the provided 1 MiB and 8 MiB prefixes, including
every golden acceptance number, is in [`RESULTS.md`](RESULTS.md).

## Scope and non-goals (no reader competition)

- **This crate does not reimplement the lean4export record model.** It does not intern expressions, build a full
  `RecordStore`, type-check, or write NDJSON. Upstream **`oxilean-export`** already owns the full NDJSON reader/writer
  and record store; **`olean-export`** owns `.olean`-side cones, axioms, digests and comparison. This crate exists for the
  one thing those do not offer: an **export-only, no-build, bounded-memory** pass for an independent auditor who cannot
  intern a 99.7 GB export (oxilean-export interning was measured upstream at 13.2 GiB for a 5.17 GB export).
- **It is not a verifier and makes no proof/truth claim.** It indexes what the stream declares and what its expression
  DAG references; it does not check types, axioms, or statement fidelity.
- **Do not add another reader here.** If a lazy/streaming reader lands upstream, consume it and keep this crate's
  index/stat/capacity role.
- **No Langlands/gln branding.** Works on any lean4export 3.1.0 stream (leading prefix or full export).

## Build and test

```sh
cargo build --release          # 0 deps, no network needed
cargo test                     # 15 unit + 17 integration tests + 1 doc test = 33 tests
cargo test --release           # same; golden prefix tests run when prefixes exist
```

Golden prefix tests look for `../../m4-scratch/export-head.ndjson` and
`../../m4-scratch/export-head-8MiB.ndjson` relative to this crate and **skip cleanly if absent**. They never download
the 12.2 GB export. Fixtures live in `fixtures/` and reproducible evidence scripts live in `scripts/`. The raw
evidence logs in `logs/` (including the generated `.idx` artifacts) stay in the source tree as development evidence and
are excluded from the published crate package via `exclude = ["logs/"]`.

## CLI

```text
lean-export-index scan <input.ndjson> [--index <out.idx>] [--window-bytes N] [--tmp DIR] [--entry-chunk-bytes N] [--json] [--no-windows]
lean-export-index stats <index.idx> [--windows] [--json]
lean-export-index lookup <index.idx> <name> [--json] [--no-edges]
lean-export-index capacity <index.idx> [--con-ron | --arena-cap-exprs N | --cover-decls N]
                      [--total-decls N] [--bytes-per-expr N] [--tail prefix|anchored]
                      [--total-lines N] [--total-bytes N] [--json]
```

Examples (run from this directory; `PRE=../../m4-scratch`):

```sh
# Stream-parse + build index; prints counts, meta summary, throughput, peak RSS, windows
./target/release/lean-export-index scan ../../m4-scratch/export-head-8MiB.ndjson --index logs/export-head-8MiB.idx --no-windows

# Inspect an index (add --windows or --json)
./target/release/lean-export-index stats logs/export-head-8MiB.idx --windows | head -20

# Resolve a name through the name-index chain; shows source line, byte span and dependency edges
./target/release/lean-export-index lookup logs/export-head.idx propext
./target/release/lean-export-index lookup logs/export-head.idx And.intro --json

# Reproduce con-ron's 69.0% accepted boundary as a calibrated arena-capacity prediction
./target/release/lean-export-index capacity logs/export-head-8MiB.idx --con-ron

# Forward prediction for a fixed arena cap (e.g. 2^30 slots) over the full reported export
./target/release/lean-export-index capacity logs/export-head-8MiB.idx \
  --arena-cap-exprs 1073741824 --total-decls 2314919 --tail anchored \
  --total-lines 1714615667 --total-bytes 99741333546
```

`scan` prints `peak RSS` from Linux `/proc/self/status` `VmHWM` when available. `scripts/run_prefixes.sh` regenerates all
logs; `scripts/cross_check.py` independently recomputes 40 sampled declarations' locations and edge sets in Python and
compares them with the index.

## Library API

Everything the CLI does is available as a library:

```rust
use lean_export_index::{
    build_index, scan_reader, IndexBuilder, BuildOptions, Index, IndexError,
    DeclKind, NameRole, ScanStats, WriteSummary, DeclLoc, RecordInfo,
    CapacityModel, TailProfile, predict, calibrate_arena_cap, calibrate_con_ron,
};
```

Key items:

- **`IndexBuilder::new(BuildOptions) -> Result<IndexBuilder>`**, **`builder.feed<R: BufRead>(reader) -> Result<ScanStats>`**,
  **`builder.write_index(path) -> Result<WriteSummary>`**. Or the one-call **`build_index(reader, path, opts)`** and
  **`scan_reader(reader, opts)`**. `feed` may be called once per builder.
- **`Index::open(path) -> Result<Index>`** (file-backed; header + meta only in memory); `header() -> &IndexHeader`,
  `meta() -> &Meta`, `digest()/digest_hex()` (SHA-256 of raw source bytes consumed).
- **`Index::lookup(name) -> Result<Option<DeclLoc>>`**: binary search over a sorted name table. `DeclLoc` carries the
  canonical primary `name`, `lookup_name`, record ordinal, `kind`, `role` (primary / inductive-type / constructor /
  recursor), source `line`, `byte_off`, `byte_len`, `type_expr`, `value_expr`, `deps` count and `edges` (sorted target
  record ordinals, self excluded).
- **`Index::record(ordinal) -> Result<RecordInfo>`**, `edges_of(ordinal)`, `primary_name(ordinal)`, `name_entries()`,
  **`windows() -> Result<Vec<WindowStats>>`**, **`stats() -> Result<PositionalStats>`**.
- **`capacity::{CapacityModel, TailProfile, predict, predict_index, calibrate_arena_cap, calibrate_con_ron, ...}`**.
- **`rss::{peak_rss_bytes, current_rss_bytes}`** (Linux best-effort).

Scan-time records are never retained as a record store: names, expression records, the const-name map and index
entries are streamed to temp files and read back through small fixed page caches.

## Input assumptions and version policy

- **Format schema: lean4export 3.1.0** (`format_ndjson.md`). The first non-blank line must be a `meta` object; missing
  meta is an error.
- **Version gate:** `meta.format.version` is parsed as `major.minor[.patch]`. **Any major other than 3 fails loudly**
  (`IndexError::UnsupportedFormatMajor { found, major }`), in both indexed and scan-only paths. A `3.x` minor other
  than `1` is accepted (the 3.1.0 schema is used) but flagged `Meta::schema_exact == false`; 3.2 is known to exist
  upstream but was **not** validated against real 3.2 data here. Unrecognised complete records fail loudly
  (`UnknownRecord`), so schema drift is not silently mis-indexed.
- **Prefixes/truncation:** a final line without a trailing newline is accepted as a complete record if it parses as
  JSON and otherwise treated as a prefix boundary: its bytes are hashed and counted in `trailing_partial_bytes` but
  not counted as a line/record. `complete_input` is true iff there are no trailing partial bytes.
- **Line counting:** `lines` counts valid JSON records **including the `meta` line**; blank lines are skipped (their
  bytes still count toward `bytes`). Line numbers reported in errors and record positions are 1-based **physical**
  line numbers in the raw stream. `byte_off` is the 0-based start of the line in the raw stream; `byte_len` excludes
  the trailing LF/CR. `bytes` is the raw byte length of everything consumed (including a trailing partial line).
- **IDs and tables:** name/expr ids are non-negative integers. Both prefixes emit them densely and sequentially
  (names 1..N, exprs 0..N-1, levels 1..N); the temp tables are sparse-file keyed so small gaps also work, but
  enormous id gaps would make temp files sparse-large. Name records must be written before they are referenced
  (declarations resolve their own names from the name chain: `Name.str pre` / `Name.num pre`).
- **Declaration records** are the six top-level kinds `axiom`, `def`, `thm`, `opaque`, `quot`, `inductive`. One
  `inductive` record is one declaration record even when it declares a mutual group; all of its type names,
  constructors and recursors are registered as lookup aliases pointing to that record.
- **Edges** are declaration-record dependencies collected by walking the expression DAG from each declaration's
  `type`/`value` roots (and all `types`/`ctors`/`recs` types plus recursor `rules[].rhs` for an inductive), following
  `Expr.const.name` and `Expr.proj.typeName`, plus `all` mutual-group name ids. Targets are mapped through the
  declared-constant table to record ordinals; **self-references are dropped**; targets are sorted/deduped. All
  references in the provided prefixes are backward (0 forward refs; 381 self refs in the 1 MiB prefix); any unresolved
  or forward reference is counted in `unresolved_const_refs` (0 in both prefixes). Edges are record-to-record: a
  constructor/recursor constant resolves to its enclosing inductive record.
- **Duplicate names:** Lean environments have unique fully-qualified names. If the stream repeats a lookup name the
  first entry (deterministic sort order) is kept and `duplicate_name_entries_skipped` is incremented; a missing
  primary entry for a record is an error.
- **Format churn:** lean4export was merged into Lean core as of v4.35.0 and format 3.2 exists. Offsets are always
  offsets into the **uncompressed** NDJSON stream, never into `.zst`. Indexes are bound to the exact byte stream via
  SHA-256; a prefix digest is not the full-export digest.

## Index file format (v1)

Little-endian binary, 2048-byte reserved header, no compression, magic `LEXPIDX\0` (`b"LEXPIDX\0"`), index format
version `u16 = 1`, flags (`bit0 = complete_input`), and **SHA-256 of the raw source stream** (`digest`). Sections are
located by offset/length pairs in the header:

| section | content |
|---|---|
| `windows` | `window_count` × 112 B: `start_line, start_byte, bytes, lines, decls, expr_records, name_records, level_records, axiom, def, thm, opaque, quot, inductive` (14 × `u64`) |
| `checkpoints` | `ceil(decl_records / 32)` × 24 B: `(records-relative offset, absolute line, absolute byte_off)` of the first record in each 32-record block |
| `records` | source-order records; each: `kind u8`, `type_expr+1` varint, `value_expr+1` varint (`0=none`), `line_delta` varint, `byte_delta` varint, `byte_len` varint, `edge_count` varint, then sorted edge targets varint-delta (first absolute, then positive deltas). Deltas are relative to the previous record; the first record of each checkpoint block stores delta 0 and takes absolute line/byte from its checkpoint. |
| `names_dir` | `(name_entries + 1)` × `u32` offsets into the name blob (sorted order) |
| `names_meta` | `name_entries` × 6 B: `record_ordinal u32`, `kind u8`, `role u8` |
| `names_blob` | sorted UTF-8 lookup names, concatenated |
| `rev` | `decl_records` × `u32`: primary name-entry index for each record ordinal |

Properties: sorted name table for O(log N) lookup by name; varint-delta records and edges; checkpoints allow random
access to any record in ≤ 31 decodes; reverse map allows record → primary name. The header also stores totals
(declaration kinds, record counts, `unresolved_const_refs`, `window_bytes`, `max_line_bytes`, meta strings
`exporter{name,version}`, `format.version`, `lean{version,githash}`, `schema_exact`). Limits: name blob and name
offsets are `u32` (< 4 GiB); lookup-name entries and record ordinals are `u32` (< 4B); expression ids are `u64`.

## Memory, disk and constant-memory statement

During `feed` the crate keeps **no record store and never buffers the export**. It holds:

- fixed page caches: expression data (128 × 64 KiB = 8 MiB), expression offsets (32 × 64 KiB = 2 MiB), const-name map
  write-back cache (32 × 64 KiB = 2 MiB), name data/offsets caches (2 MiB + 1 MiB); plus a bounded name-component cache
  (4 MiB soft cap, cleared when exceeded);
- one external-sort chunk of name entries (default 4 MiB) flushed to sorted run files and k-way merged;
- one input line buffer (bounded by longest line) and per-declaration DFS scratch (`HashSet` of reachable expr ids for
  the current declaration only);
- in-memory tables proportional to record count, not byte count: windows (`112 B` each; default 1 MiB windows →
  ~10.6 MB at full-export size), checkpoints (`24 B` per 32 records → ~1.7 MB at 2.3 M decls).

So memory is **bounded and independent of export byte size except for small per-window/per-checkpoint metadata and
one declaration's reachable DAG**. Measured peak RSS: **6.16 MB** (1 MiB prefix), **17.5 MB** (8 MiB prefix) — see
`RESULTS.md`. Temp disk is proportional to expression records (compact records + 8 B offset per expr) plus names and
const map; the workspace is removed on drop. Temp file directory defaults to the system temp dir; pass `--tmp DIR` or
`BuildOptions::tmp_dir` to place it elsewhere.

## Checker-capacity model

`capacity` models a checker that allocates one expression-constructor slot per expression record it consumes into a
fixed arena of `arena_cap_exprs` slots and does not free during a run. Coverage is integrated over the index's
**positional windows** (per-window `expr_records`, `lines`, `bytes`, `decls`), never over one global ratio. Two tail
extrapolations are supported when `total_decls` exceeds the indexed declarations:

- `TailProfile::last_window()` (`--tail prefix`): continue at the last window's rates. **Wrong for a short prefix**: the
  first 8 MiB of the real export has ~92.5 lines/decl, while the audit-reported full export averages ~740 lines/decl,
  so declaration density grows strongly with position; this mode drastically underestimates the arena cap.
- `TailProfile::anchored(total_lines, total_bytes, expr_per_line_ratio)` (`--tail anchored`): derive tail
  lines/bytes per declaration from known full-export totals and tail expr/decl from the expr-per-line ratio measured
  on the indexed part. `--con-ron` uses the audit-reported totals and this anchored tail by default.

Assumptions (stated honestly):

- con-ron's source was **not inspected**; the model is a predictive model. The audit page reports that con-ron accepted
  the first **1,071,000,000 lines** (61.3 GB, **1,598,150 of 2,314,919 declarations = 69.037%**) and declined at
  **1,285,000,000 lines** with `declined: arena: expr constructor at capacity`. Therefore the true cutoff is only
  **bracketed** between those two tested prefixes; 69.0% is the accepted lower bound, not an exact boundary.
- The anchored tail is uniform over the remaining declarations; this overestimates the lines covered at the accepted
  declaration count. The 1,184,618,743 figure is **expr slots** — a decl-anchored arena-bracket upper bound — not
  lines, so it must not be read as "1.185 B lines" against the reported 1.071 B lines. The arena-cap bracket is
  reported both from the declaration-calibrated model and from line counts × measured expr/line ratio.
- The 48 bytes/expr RAM figure in CLI output is only a scaling illustration, not a con-ron measurement.

With the anchored tail, calibrating the arena cap so the forward prediction covers 1,598,150 declarations yields a cap
of **1,088,853,722** expression slots and **69.037%** coverage (exact reproduction); the bracket runs to
**1,184,618,743** slots (declined-lines prefix), and a `2^30`-slot arena predicts **68.086%** — close to the reported
69.0% but not identical.

## Limits and what is blocked without the full stream

- **Full-export index size and build throughput are not measured.** They are projected in `RESULTS.md` from prefix
  rates and clearly labelled `[inferred]`; the 12.2 GB zst / 99.7 GB export was not downloaded.
- **Solution declarations are not reachable.** They come last in topological order and the export is a single zstd
  frame with no random access (a mid-file byte range fails to decompress), so this prototype cannot validate anything
  about `Results.*` solution declarations, their axioms, or their final declaration counts.
- **Shard feasibility is blocked** on the unknown shared-base size; this crate only supplies the index that
  `lean-export-shard` would plan over.
- Format 3.2 was not validated on real data; `lean4export` is now maintained in Lean core and its shape may change.
- Edges are record-level constant references, not a transitive closure, an axiom footprint, or a statement digest.
  Axiom closure/digests belong to `olean-export`/`lean-export-shard` follow-ons.
- Temp disk during indexing is O(expression records) (estimated ~20-30 GB for the full export) — bounded memory, not
  bounded disk. A production version could shrink or eliminate the expr offset table and name dir.

See [`RESULTS.md`](RESULTS.md) for the golden checklist, exact commands, measured numbers, projections and risks.

## License

MIT OR Apache-2.0 — see [`LICENSE-MIT`](LICENSE-MIT) and
[`LICENSE-APACHE`](LICENSE-APACHE). Copyright (c) 2026 Casey DiGennaro /
SuperInstance.
