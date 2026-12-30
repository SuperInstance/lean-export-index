# Changelog

All notable changes to `lean-export-index` are recorded here. Format loosely
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Claims are
labelled `[proved]`, `[measured]`, `[design]`, `[inferred]`, `[unverified]`.

> Fix record note: `lean-export-index` and `lean-export-shard` share a path
> dependency and were fixed in lockstep; their per-finding fix ledger lives in
> `../lean-export-shard/FIX-NOTES.md` (there is no local `FIX-NOTES.md` in this
> crate).

## [0.1.5] - 2026-12-30

### Fixed
- clippy 1.101 drift: needless_range_loop rewrite, behavior-preserving.
  `src/scan.rs` and `src/store.rs` now iterate the child slice directly
  (`&node.children[..node.n_children as usize]`) instead of indexing it with a
  range loop. Index bytes, digests and golden outputs are unchanged.

### Changed
- The published manifest is the human `Cargo.toml` again (it had been replaced
  by the cargo-normalized copy); `repository`, `homepage` and
  `documentation` values are unchanged and `.github/` is now excluded from
  the package. No behaviour change beyond the rewrite above.

## [0.1.3] - 2026-12-30

### Changed
- Metadata only: add `repository` (GitHub) and `homepage` (crates.io) links; no code changes.

## [0.1.2] - 2026-12-30

### Changed
- Metadata only: added `documentation = "https://docs.rs/lean-export-index"` to Cargo.toml so
  docs.rs is linked from crates.io (the 0.1.x crates were published before the
  documentation metadata convention). No code or behaviour change.

## [0.1.1] - 2026-12-30

Release fix for the published 0.1.0 crate. No source or behavior changes.

### Fixed

- Shipped `Cargo.lock` regenerated as lockfile version 3 with cargo 1.73.0 so
  the declared `rust-version = "1.73"` floor can build the published tarball
  (v4 previously failed with `lock file version 4 was found`). [proved]
- Documentation corrections (IE-DOC follow-up): `README.md` and `RESULTS.md` no
  longer describe the 1,184,618,743 figure as projected lines; it is a
  decl-anchored arena-bracket upper bound in **expr slots**, not lines.
  `README.md`/`RESULTS.md` now state the declared `rust-version = "1.73"`
  floor alongside the 1.99.1 build/test toolchain. [proved]

## [0.1.0] - 2026-12-30

Stage-3 release candidate after review fixes, independent re-verification (G1
READY with Low R1 only), and G2 independent checks PASS (numeric/schema/determinism).
Publication remains held pending G4 user go.

### Added

- CLI broken-pipe panic hook: output piped to a short reader exits 0 instead of
  panicking rc 101 (IE-PIPE). [proved]
- Stricter leaf-record type/range validation (`sort`/`bvar` non-negative ints,
  `natVal` decimal string, `strVal` string) and consistent blank-line/physical-line
  handling across scan/lookup paths (IE-5/IE-6). [proved]
- Six regression tests; tests grew from 27 to **33** (15 unit + 17 integration +
  1 doc), debug and release. [proved]

### Fixed

- IE-1: malformed index header debug panic / release wrap on unchecked length
  products; now `IndexError::BadIndex` via checked arithmetic. [measured]
- IE-2: overlapping sections / offsets inside the 2048-byte header reserve
  rejected; `stats --windows` cannot read garbage windows. [measured]
- IE-3: capacity edge cases — `--total-decls 0` no longer emits
  `"accepted_fraction":inf`; `--cover-decls > total` rejected; anchored tails
  error on inconsistent totals/ratio instead of reporting spurious 100% feasible.
  [measured]
- IE-4: `scan` treats any line that parses as JSON as a complete record
  regardless of trailing newline, rejecting unknown/non-object tails consistently.
  [measured]
- IE-5: blank/whitespace-only lines skipped consistently; error/record line
  numbers are 1-based physical lines. [measured]
- IE-6: malformed `Expr.bvar`/`natVal`/`strVal` payloads rejected. [measured]
- IE-7 / SH-G7: byte-budget re-check (implemented in the shard planner) uses the
  exact renumbered byte length so a closure that fits at an exact-byte budget is
  not over-split; the index crate itself has no shard byte bound. [measured]
- IE-DOC1/IE-DOC2: corrected documentation numbers — throughput
  74.8/63.8 MB/s → **87.69 MB/s** (1 MiB, 0.088 s) / **76.97 MB/s** (8 MiB,
  0.817 s); “1.185B lines” → **1,184,618,743 expr slots**; 77.4 B/decl →
  **77.554 B/decl**; full-export index projection ≈179 MB → **≈180 MB**.
  [measured; `logs/time-*.out`, `logs/capacity-con-ron.log`]

### Changed

- **No index-format or wire-format version change**: index format v1 and
  lean4export 3.1.x handling remain. Malformed inputs previously accepted or
  panic-prone (IE-1..IE-6) are now rejected with explicit errors, which is a
  behavioral tightening for malformed-input callers. [design/proved]
- Physical line numbers for blank-line-containing streams changed (golden
  prefixes have no blank lines; anchors unchanged). [proved]
- Index SHA-256 hashes are unchanged: `5c82b61e…` (1 MiB),
  `4612f4c8…` (8 MiB). [proved; G2 s3-06]

### Baselines

Anchors unchanged (evidence G2 s3-04 and RESULTS.md):

- 1 MiB prefix: **2,275** decls / **65.115** lines/decl / index **147,780 B =
  1.911%**.
- 8 MiB prefix: **12,877** decls / **92.548** lines/decl / index **998,663 B =
  1.587%**; **77.554 B/decl**.
- `2^30` arena model: **1,576,126** decls = **68.086%** (lines 1,164,727,523;
  bytes 67,751,596,522).
- con-ron calibration cap: **1,088,853,722** slots → **1,598,150 = 69.037%**.
- Tests: 27 → 33.

### Limitations

Equal anchored totals / zero ratio free tail silently reports 100% feasible (R1);
`format.version` with 2 components (`3.1`) is accepted as `schema_exact=true`
(F14 observation); malformed non-closed streams with `unresolved_const_refs=0`
can be accepted by index-based planning while prefix planning rejects them;
conservative byte bounds and shard feasibility remain as documented in README
(full 99.7 GB export not downloaded; projections are `[inferred]`). Not a verifier;
makes no proof/truth claim.
