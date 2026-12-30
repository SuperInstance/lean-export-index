# RESULTS.md — lean-export-index (Stage-3 prototype)

Environment: declared `rust-version = "1.73"` floor; built and tested with rustc 1.99.1 (`58cf8f9c3 2026-10-13`),
cargo 1.99.1 (`5f94df478 2026-08-27`), Linux (WSL2), 0 external dependencies. Inputs: `../../m4-scratch/export-head.ndjson` (1 MiB compressed prefix, 7,733,248 B) and
`../../m4-scratch/export-head-8MiB.ndjson` (8 MiB compressed prefix, 62,914,560 B). Nothing was downloaded; the
twelve logs and both index files in `logs/` were produced by `scripts/run_prefixes.sh`.

Labels: `[proved]` reproduced by tests/commands here; `[measured]` logged number; `[design]` implementation choice;
`[inferred]` projection from measurements; `[unverified]` external/audit claim not independently checked here.

## 1. Golden acceptance checklist

| Requirement | Expected | Observed | Status |
|---|---|---|---|
| 1 MiB bytes | 7,733,248 | 7,733,248 | **[proved]** match |
| 1 MiB lines | 148,137 | 148,137 valid JSON records incl. meta (26-byte partial tail excluded and logged) | **[proved]** match |
| 1 MiB declaration records | 2,275 | 2,275 | **[proved]** match |
| 1 MiB kinds | 1,143 thm / 953 def / 171 inductive / 4 quot / 3 axiom / 1 opaque | 1,143 / 953 / 171 / 4 / 3 / 1 | **[proved]** match |
| 8 MiB bytes | 62,914,560 | 62,914,560 | **[proved]** match |
| 8 MiB lines | 1,191,740 | 1,191,740 (final line complete, no trailing newline, counted) | **[proved]** match |
| 8 MiB declaration records | 12,877 | 12,877 | **[proved]** match |
| 8 MiB kinds | 8,646 thm / 3,755 def / 465 inductive / 4 quot / 3 axiom / 4 opaque | 8,646 / 3,755 / 465 / 4 / 3 / 4 | **[proved]** match |
| meta exporter | lean4export 3.1.0 | lean4export 3.1.0 | **[proved]** match |
| meta format | 3.1.0 | 3.1.0 | **[proved]** match |
| meta Lean | 4.34.1, githash `5045d0056413266e57c625dcd7c365b10e377c52` | 4.34.1, same githash | **[proved]** match |
| unknown major fails loud | fail | `format 4.0.0` → `UnsupportedFormatMajor { major: 4, found: "4.0.0" }` in `build_index` and `scan_reader` | **[proved]** match |
| name chain first 3 axioms | `propext`, `Quot.sound`, `Classical.choice` | record 466 / 525 / 846 at lines 16,733 / 19,450 / 39,125 | **[proved]** match |
| 8 MiB RSS < 64 MB | < 64 MB | peak RSS **17.51 MB** (`VmHWM` 17,514,496 B; `/usr/bin/time -v` max RSS 17,240 KB ≈ 17.6 MB) | **[proved]** match |
| index ≤ 5% of uncompressed prefix | ≤ 5% | 1 MiB: 147,780 B = **1.911%**; 8 MiB: 998,663 B = **1.587%** | **[proved]** match |
| positional stats per window | ~65.1 lines/decl first 1 MiB, ~92.5 first 8 MiB; not one global ratio | 65.115 (1 MiB prefix) and 92.548 (8 MiB prefix) cumulative; 60 windows on the 8 MiB prefix range **37.01–265.87** lines/decl | **[proved]** match |
| throughput MB/s | measured | 1 MiB: 0.087–0.088 s ≈ **87.5–89.0 MB/s**; 8 MiB: 0.788–0.838 s ≈ **75.1–79.8 MB/s** (decimal MB/s; 72.0–76.1 MiB/s) | **[measured]** |
| capacity model reproduces 69.0% | predictable limit given arena cap | anchored calibration: cap 1,088,853,722 slots → covered 1,598,150 decls = **69.037%**; `2^30` cap predicts 68.086% | **[proved]** match (model) |

No golden number mismatched. Nuances that are not mismatches: the 1 MiB prefix ends with a 26-byte partial JSON line
(`{"app":{"arg":19,"fn":1321`, no newline) which is deliberately excluded from `lines` (hence 148,137, not 148,138)
and recorded in `trailing_partial_bytes`; the 8 MiB prefix's final line is complete JSON without a trailing newline and
is counted, so `complete_input = true`. Line counts include the `meta` line, matching the M4 measurement recipe.

## 2. Measured runs (logs/)

Commands (all from this crate directory):

```sh
cargo test > logs/tests-debug.log 2>&1            # 15 unit + 17 integration + 1 doc test = 33 tests, all pass
cargo test --release > logs/tests-release.log 2>&1
bash scripts/run_prefixes.sh                      # regenerates all logs and both .idx files
```

Individual scan measurements (`logs/time-1MiB.err`, `logs/time-8MiB.err`, `logs/scan-*.log`):

| metric | 1 MiB prefix (`export-head.ndjson`) | 8 MiB prefix (`export-head-8MiB.ndjson`) |
|---|---|---|
| source bytes | 7,733,248 | 62,914,560 |
| valid records (lines) | 148,137 | 1,191,740 |
| declaration records | 2,275 | 12,877 |
| name / level / expr / meta records | 13,618 / 87 / 132,156 / 1 | 79,813 / 405 / 1,098,644 / 1 |
| trailing partial bytes | 26 | 0 (complete) |
| max line bytes | 1,376 | 1,810 |
| unresolved const refs | 0 | 0 |
| duplicate name entries skipped | 0 | 0 |
| name entries in index | 2,645 | 13,870 |
| index file bytes | 147,780 (1.911%) | 998,663 (1.587%) |
| peak RSS (`VmHWM`) | 6.16 MB (6,164,480 B) | 17.51 MB (17,514,496 B) |
| `/usr/bin/time -v` max RSS | 5,904 KB | 17,240 KB |
| wall time | 0.087–0.088 s | 0.788–0.838 s |
| throughput | 87.5–89.0 MB/s | 75.1–79.8 MB/s |
| lines/decl (cumulative) | 65.115 | 92.548 |
| expr records/decl (cumulative) | 58.091 | 85.318 |
| source SHA-256 | `6f6ce8fd…e263` (in `logs/scan-1MiB.log`) | `507a6655…ae17` (in `logs/scan-8MiB.log`) |
| index file SHA-256 | `5c82b61e03992482d4639de4e589d38aee3a94fa5971fd5f3a72b0ace76c4146` | `4612f4c8f3fff70c15e248a0e69bbee5396f54071bacb04a4a33beac8743bab9` |

All `[measured]` from `logs/scan-1MiB.log`, `logs/scan-8MiB.log`, `logs/time-*.err`, `logs/tests-*.log`.

### 8 MiB index section breakdown `[measured]` (`stats logs/export-head-8MiB.idx`)

header 2,048 B; windows 6,720 B; checkpoints 9,672 B; records 407,173 B; names_dir 55,484 B; names_meta 83,220 B;
names_blob 382,838 B; rev 51,508 B; total 998,663 B = 77.554 B per declaration on this prefix.

### Positional windows `[measured]`

- 1 MiB prefix: 8 windows of 1 MiB (last partial); cumulative 65.115 lines/decl.
- 8 MiB prefix: 60 windows; per-window lines/decl ranges **37.01 to 265.87** (e.g. window 0: 18,727 lines / 506 decls =
  37.01; window 51: 21,004 lines / 79 decls = 265.87). Full listing in `logs/stats-8MiB-windows.log`. This confirms
  density is strongly positional; using the cumulative 92.5 ratio as a global model would mis-estimate any tail.

### Name-chain / lookup evidence `[proved]`

`logs/lookup-axioms.log`: `propext` (record 466, line 16,733, byte 942,994, len 70, 2 edges), `Quot.sound` (record 525,
line 19,450, byte 1,091,665, len 71, 3 edges), `Classical.choice` (record 846, line 39,125, byte 2,117,201, len 71,
1 edge). The test also walks records in source order and asserts these are the first three axiom records. `And.intro`
resolves through the name chain to primary name `And` (record 0, role constructor, kind inductive).
`scripts/cross_check.py` independently recomputes 40 randomly sampled declarations (record ordinal, line, byte offset,
byte length, kind, and full edge set) in Python: **checked 40, mismatches 0** (`logs/cross-check.log`).

## 3. Checker-capacity model results

`[unverified]` external inputs from Sutherland's audit page (2026-12-29 15:31 UTC), quoted in
`../../docs/M4-SYNTHESIS.md` and `../../inputs/sutherland-audit.md`: full export 99.7 GB / 1,714,615,667 lines /
2,314,919 declarations; con-ron accepted first 1,071,000,000 lines (61.3 GB, 1,598,150 decls = 69.037%) and declined at
1,285,000,000 lines with `declined: arena: expr constructor at capacity`. con-ron's source was not inspected.

`[measured]` from `capacity logs/export-head-8MiB.idx --con-ron` (`logs/capacity-con-ron.log`), anchored tail
(`TailProfile::anchored(1,714,615,667 lines, 99,741,333,546 B, expr/line 0.9219)`, total 2,314,919 decls):

- tail rates: 686.163 expr/decl, 744.306 lines/decl, 43,300 B/decl over 2,302,042 tail decls (12,877 indexed);
- calibrated arena cap: **1,088,853,722** expression-constructor slots;
- forward prediction at that cap: covered **1,598,150 / 2,314,919 = 69.037%**, `feasible = false`, boundary in tail;
- projected total required exprs 1,580,673,818; excess over cap 491,820,096;
- declined-lines prefix maps to 1,737,716.1 declarations → decl-anchored bracket **[1,088,853,722, 1,184,618,743]**
  slots; at 48 B/slot that is [52.26 GB, 56.86 GB] (illustrative scaling only);
- line-anchored bracket (measured expr/line 0.9219 × [1.071e9, 1.285e9] lines): **[987,335,933, 1,184,618,743]** slots;
- a `2^30` = 1,073,741,824-slot arena predicts **1,576,126 decls = 68.086%** (`logs/capacity-2pow30.log`), close to
  the reported 69.0%; the calibrated cap for exact 69.037% is 1.089e9 slots.

`[proved]` tests assert: calibration yields exactly 1,598,150 covered decls and fraction 0.69037; cap_low < cap_high;
2^30 prediction is in (65%, 70%); the naive last-window tail (`--tail prefix`) yields only 119,748,613 slots and a
nonsensical projected total of 193M lines (it cannot reach the 1.285B-line declined prefix), demonstrating why
anchoring to full-export totals is required for a short prefix.

`[inferred]` interpretation: the 69.0% boundary is a predictable arena-capacity limit under the model (cumulative
expression constructors consumed ~ cap), but the exact cap is only bracketed by the two tested prefixes; 69.0% is the
accepted lower bound, not the exact cutoff. Tail uniformity overestimates covered lines at the accepted decl count, a
known approximation error. The 1,184,618,743 figure quoted in the bracket is **expr slots** — a decl-anchored
arena-bracket upper bound — not lines, so it must not be read as "1.185B lines" vs the reported 1.071B lines.
Model assumption: one arena slot per expression record consumed, never freed; con-ron internals are unverified.

## 4. Projections and blocked facts

- `[inferred]` **Full-export scan+index time**: 99,741,333,546 B ÷ (75–80 MB/s measured on 8 MiB) ≈ **1,247–1,330 s
  (20.8–22.2 min; ~21.6 min at 77 MB/s)**, assuming throughput stays linear. Later declarations are ~8× larger on
  average (740.7 vs 92.5 lines/decl), so throughput could differ; **not measured**.
- `[inferred]` **Full-export index size**: 77.554 B/decl on the 8 MiB prefix × 2,314,919 decls ≈ 180 MB plus ~11 MB of
  1 MiB windows ≈ **~190 MB** if per-declaration name/edge sizes stay at prefix levels. Later declarations are larger
  and may reference more constants, so a range of **~180–500 MB** is plausible; **unverified/blocked** (M4's budget
  was ~100–250 MB).
- `[inferred]` **Full-export RSS**: bounded caches (~19 MB max) + windows (~11 MB) + checkpoints (~1.7 MB) + largest
  declaration DFS set → likely **< 64 MB** and roughly flat; **not measured**.
- `[inferred]` **Temp disk**: proportional to expression records (compact expr records + 8 B offset each + names/const
  map); on the 8 MiB prefix ~18–25 MB scratch for 63 MB input (removed on drop); full export could need ~20–35 GB of
  scratch disk. **Not measured** on the full stream.
- **Blocked without the full stream** `[unverified]`: full-export index size/throughput; anything about solution
  declarations (they are last in topological order and the export is a single zstd frame with no random access — a
  5 GB-offset Range fails, already recorded in Stage 2); shard feasibility (depends on the unknown shared-base size);
  validation of format 3.2 on real data.

## 5. Tests, files, and exact commands

```sh
cargo build --release
cargo test                    # debug: 15 unit + 17 integration + 1 doc = 33 tests, pass (logs/tests-debug.log)
cargo test --release          # release: same 33 tests, pass (logs/tests-release.log)
bash scripts/run_prefixes.sh  # regenerates logs/*.idx + logs/scan-*.log + capacity/lookup/stats/time logs
python3 scripts/cross_check.py > logs/cross-check.log
```

Key files: `src/scan.rs` (stream parser + builder), `src/store.rs` (temp tables, page cache, expr encoding),
`src/index.rs` (header/format v1, lookup, record decode), `src/capacity.rs` (positional capacity model), `src/json.rs`,
`src/meta.rs`, `src/sha256.rs`, `src/main.rs` (CLI), `tests/integration.rs` (fixture + golden prefix tests),
`fixtures/tiny*.ndjson`, `scripts/`, `logs/`.

Test coverage: tiny fixture counts/kinds/meta/digest/index round-trip/lookup/alias role/edges/numeric name chain
(`A.0`)/line+byte spans/windows; complete vs truncated input; unknown major 4 fails loud (index + scan-only); 3.2
accepted but flagged; missing meta, malformed JSON and unknown record fail loud; multi-run external sort (1,500 long
names over >64 KiB chunk → merge + lookup + sorted enumeration); mutual `all` self-id handling; positional capacity
on tiny index; golden 1 MiB and 8 MiB prefixes (auto-skip when files absent).

## 6. Mismatches, risks, uncertainties

- **Golden mismatches: none** (all numbers in §1 matched; see the line-counting nuance above).
- **Index format is a prototype v1** `[design]`: name blob offsets and entry ordinals are `u32`; the `rev` map is a
  flat u32 array (4 B/decl). It is not a stability promise; format churn (3.1 → 3.2, exporter moved into Lean core
  v4.35+) may require changes. `digest` binds an index to the exact raw prefix/full bytes, so a prefix index cannot
  be extended without re-scanning.
- **Edges are direct record-level references**, self-excluded, including `proj.typeName` and `all` ids that resolve
  backward. Forward/unresolved const refs are counted (0 in both prefixes) rather than failing; a malformed topology
  could therefore leave edges incomplete while the count is non-zero.
- **Name resolution follows `pre` chains**; cycles or depth > 4096 are rejected as `UnresolvedName`. Names with JSON
  escapes are unescaped (including UTF-16 surrogate pairs; lone surrogates become U+FFFD).
- **Capacity model:** con-ron internals unverified; anchored tail assumes uniform density over the unseen ~99.6% of
  declarations and a fixed expr-per-line ratio (0.9219 measured on the 8 MiB prefix). Both brackets are logical
  brackets from the two prefixes actually tested by the auditor, not an exact cutoff.
- **Temp scratch cleanup** uses `remove_dir_all` on drop; a crashed process leaves its `lean-export-index-<pid>-*`
  directory in the temp dir. No secrets are read or written; input is treated as untrusted JSON with bounded nesting
  (depth 64) and explicit parse errors.
- **Full-export extrapolations (throughput, index size, RSS, scratch disk) are `[inferred]` only**; the 12.2 GB export
  was deliberately not downloaded.
