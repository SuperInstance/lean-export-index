use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lean_export_index::capacity::{
    calibrate_con_ron, predict, CapacityModel, CON_RON_ACCEPTED_DECLS, CON_RON_ACCEPTED_LINES,
    CON_RON_DECLINED_LINES, CON_RON_TOTAL_BYTES, CON_RON_TOTAL_DECLS, CON_RON_TOTAL_LINES,
};
use lean_export_index::sha256::Sha256;
use lean_export_index::{
    build_index, scan_reader, BuildOptions, DeclKind, Index, IndexError, NameRole, TailProfile,
};

const TINY_WITH_PARTIAL: &str = include_str!("../fixtures/tiny.ndjson");
const TINY_FULL: &str = include_str!("../fixtures/tiny-full.ndjson");

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!(
            "lean-export-index-test-{}-{}-{}",
            std::process::id(),
            tag,
            nanos
        ));
        fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn opts_in(dir: &Path) -> BuildOptions {
    BuildOptions {
        tmp_dir: Some(dir.join("tmp")),
        ..Default::default()
    }
}

fn build(
    bytes: &[u8],
    opts: BuildOptions,
    dir: &Path,
) -> Result<
    (
        lean_export_index::ScanStats,
        lean_export_index::WriteSummary,
        Index,
    ),
    IndexError,
> {
    let idx_path = dir.join("test.idx");
    let (stats, summary) = build_index(BufReader::new(bytes), &idx_path, opts)?;
    let idx = Index::open(&idx_path)?;
    Ok((stats, summary, idx))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    lean_export_index::sha256::hex(&h.finalize())
}

#[test]
fn tiny_fixture_counts_lookup_edges_and_roundtrip() {
    let dir = TempDir::new("tiny");
    let bytes = TINY_WITH_PARTIAL.as_bytes();
    let (stats, summary, idx) = build(bytes, opts_in(dir.path()), dir.path()).unwrap();
    let pos = &stats.positional;
    assert_eq!(pos.bytes, bytes.len() as u64);
    assert_eq!(pos.lines, 39);
    assert_eq!(pos.meta_records, 1);
    assert_eq!(pos.name_records, 14);
    assert_eq!(pos.level_records, 1);
    assert_eq!(pos.expr_records, 14);
    assert_eq!(pos.decls, 9);
    assert_eq!(pos.kinds.axiom, 4);
    assert_eq!(pos.kinds.def, 1);
    assert_eq!(pos.kinds.thm, 1);
    assert_eq!(pos.kinds.opaque, 1);
    assert_eq!(pos.kinds.quot, 1);
    assert_eq!(pos.kinds.inductive, 1);
    assert_eq!(stats.kinds().total(), 9);
    assert!(!stats.complete_input);
    assert_eq!(
        stats.trailing_partial_bytes,
        TINY_WITH_PARTIAL.len() as u64 - TINY_FULL.len() as u64
    );
    assert_eq!(stats.unresolved_const_refs, 0);
    assert_eq!(stats.duplicate_name_entries_skipped, 0);
    // Positional windows sum to the totals.
    assert_eq!(pos.windows.iter().map(|w| w.bytes).sum::<u64>(), pos.bytes);
    assert_eq!(pos.windows.iter().map(|w| w.lines).sum::<u64>(), pos.lines);
    assert_eq!(pos.windows.iter().map(|w| w.decls).sum::<u64>(), pos.decls);

    // Meta + digest.
    let meta = idx.meta();
    assert_eq!(meta.exporter_name, "lean4export");
    assert_eq!(meta.exporter_version, "3.1.0");
    assert_eq!(meta.format_version, "3.1.0");
    assert_eq!(meta.lean_version, "4.34.1");
    assert_eq!(
        meta.lean_githash,
        "5045d0056413266e57c625dcd7c365b10e377c52"
    );
    assert!(meta.schema_exact);
    assert_eq!(idx.digest_hex(), sha256_hex(bytes));
    let h = idx.header();
    assert_eq!(h.source_bytes, bytes.len() as u64);
    assert_eq!(h.decl_records, 9);
    assert_eq!(h.name_records, 14);
    assert_eq!(h.level_records, 1);
    assert_eq!(h.expr_records, 14);
    assert_eq!(
        h.trailing_partial_bytes,
        TINY_WITH_PARTIAL.len() as u64 - TINY_FULL.len() as u64
    );
    assert!(!h.complete_input);
    assert_eq!(summary.decl_records, 9);
    assert_eq!(summary.name_entries, 11); // 9 primary names + 2 inductive aliases (mk, rec)
                                          // The index stores metadata only, never source records; its size is tiny.
    assert!(
        summary.index_bytes < 4096,
        "index too large: {}",
        summary.index_bytes
    );

    // Lookups: primary names, inductive aliases, numeric name chain.
    let b = idx.lookup("B").unwrap().unwrap();
    assert_eq!(b.name, "B");
    assert_eq!(b.record, 0);
    assert_eq!(b.kind, DeclKind::Axiom);
    assert_eq!(b.role, NameRole::Primary);
    assert_eq!(b.line, 31);
    assert_eq!(b.deps, 0);
    assert_eq!(b.type_expr, Some(0));
    assert_eq!(b.value_expr, None);

    let d = idx.lookup("D").unwrap().unwrap();
    assert_eq!(d.record, 2);
    let num = idx.lookup("A.0").unwrap().unwrap();
    assert_eq!(num.name, "A.0");
    assert_eq!(num.record, 3);
    assert_eq!(num.kind, DeclKind::Axiom);

    let f = idx.lookup("f").unwrap().unwrap();
    assert_eq!(f.record, 4);
    assert_eq!(f.kind, DeclKind::Def);
    assert_eq!(f.edges, vec![0]);
    assert_eq!(f.type_expr, Some(4));
    assert_eq!(f.value_expr, Some(6));
    assert_eq!(idx.primary_name(0).unwrap(), "B");

    let t = idx.lookup("T").unwrap().unwrap();
    assert_eq!(t.record, 5);
    assert_eq!(t.kind, DeclKind::Thm);
    assert_eq!(t.edges, vec![0, 1]);
    assert_eq!(t.deps, 2);

    let p = idx.lookup("P").unwrap().unwrap();
    assert_eq!(p.kind, DeclKind::Opaque);
    assert_eq!(p.edges, vec![0, 2]);

    let q = idx.lookup("Q").unwrap().unwrap();
    assert_eq!(q.kind, DeclKind::Quot);
    assert_eq!(q.edges, vec![0]);

    let ind = idx.lookup("Ind").unwrap().unwrap();
    assert_eq!(ind.kind, DeclKind::Inductive);
    assert_eq!(ind.role, NameRole::Primary);
    assert_eq!(ind.record, 8);
    assert_eq!(ind.edges, vec![0]);
    let mk = idx.lookup("Ind.mk").unwrap().unwrap();
    assert_eq!(mk.name, "Ind");
    assert_eq!(mk.lookup_name, "Ind.mk");
    assert_eq!(mk.role, NameRole::Constructor);
    assert_eq!(mk.record, 8);
    let rec = idx.lookup("Ind.rec").unwrap().unwrap();
    assert_eq!(rec.role, NameRole::Recursor);
    assert_eq!(rec.kind, DeclKind::Inductive);

    assert!(idx.lookup("does.not.exist").unwrap().is_none());

    // Line/byte positions are exact against the source lines.
    let full_lines: Vec<&str> = TINY_FULL.lines().collect();
    let mut off = 0u64;
    for (i, line) in full_lines.iter().enumerate() {
        if i == 30 {
            assert_eq!(b.byte_off, off);
            assert_eq!(b.byte_len, line.len() as u64);
        }
        off += line.len() as u64 + 1;
    }

    // Record table access and name entry enumeration.
    let recs: Vec<u32> = (0..9).map(|i| idx.record(i).unwrap().ordinal).collect();
    assert_eq!(recs, (0..9).collect::<Vec<u32>>());
    let entries = idx.name_entries().unwrap();
    assert_eq!(entries.len(), 11);
    let names: Vec<&str> = entries.iter().map(|e| e.0.as_str()).collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);

    // Stats from the reopened index match scan stats.
    let st = idx.stats().unwrap();
    assert_eq!(st.bytes, pos.bytes);
    assert_eq!(st.lines, pos.lines);
    assert_eq!(st.decls, pos.decls);
    assert_eq!(st.kinds, pos.kinds);
    assert_eq!(st.windows.len(), pos.windows.len());
    assert_eq!(st, *pos);
}

#[test]
fn tiny_complete_input_without_partial() {
    let dir = TempDir::new("tiny_full");
    let bytes = TINY_FULL.as_bytes();
    let (stats, summary, idx) = build(bytes, opts_in(dir.path()), dir.path()).unwrap();
    assert!(stats.complete_input);
    assert_eq!(stats.trailing_partial_bytes, 0);
    assert_eq!(stats.positional.lines, 39);
    assert_eq!(stats.positional.decls, 9);
    assert!(idx.header().complete_input);
    assert_eq!(
        summary.index_bytes,
        fs::metadata(dir.path().join("test.idx")).unwrap().len()
    );
    // Same counts as the truncated version (the partial line is ignored).
    assert!(idx.lookup("propext").unwrap().is_none());
}

#[test]
fn version_gate_fails_loud_on_unknown_major() {
    let bad = TINY_FULL.replace(
        "\"format\":{\"version\":\"3.1.0\"}",
        "\"format\":{\"version\":\"4.0.0\"}",
    );
    assert_ne!(bad, TINY_FULL);
    let err = build(
        bad.as_bytes(),
        BuildOptions::default(),
        TempDir::new("v4").path(),
    )
    .unwrap_err();
    match &err {
        IndexError::UnsupportedFormatMajor { found, major } => {
            assert_eq!(*major, 4);
            assert_eq!(found, "4.0.0");
        }
        other => panic!("expected UnsupportedFormatMajor, got {other:?}"),
    }
    let msg = err.to_string();
    assert!(
        msg.contains("unsupported export format major version 4"),
        "{msg}"
    );
    // Even scan_reader must fail loud (no silent best-effort parse).
    let err2 = scan_reader(BufReader::new(bad.as_bytes()), BuildOptions::default()).unwrap_err();
    assert!(matches!(err2, IndexError::UnsupportedFormatMajor { .. }));
}

#[test]
fn minor_3_2_is_accepted_but_flagged() {
    let v32 = TINY_FULL.replace(
        "\"format\":{\"version\":\"3.1.0\"}",
        "\"format\":{\"version\":\"3.2.0\"}",
    );
    let dir = TempDir::new("v32");
    let (_, _, idx) = build(v32.as_bytes(), opts_in(dir.path()), dir.path()).unwrap();
    assert_eq!(idx.meta().format_minor, 2);
    assert!(!idx.meta().schema_exact);
    assert_eq!(idx.record_count(), 9);
}

#[test]
fn missing_meta_and_malformed_records_fail_loud() {
    let dir = TempDir::new("errors");
    // Empty input.
    let e = build(b"", opts_in(dir.path()), dir.path()).unwrap_err();
    assert!(matches!(e, IndexError::MissingMeta), "{e}");
    // First record is not meta.
    let e = build(
        b"{\"in\":1,\"str\":{\"pre\":0,\"str\":\"A\"}}\n",
        opts_in(dir.path()),
        dir.path(),
    )
    .unwrap_err();
    assert!(matches!(e, IndexError::MissingMeta), "{e}");
    // Malformed complete line.
    let mut s = TINY_FULL.to_string();
    s.push_str("{not json}\n");
    let e = build(s.as_bytes(), opts_in(dir.path()), dir.path()).unwrap_err();
    assert!(matches!(e, IndexError::MalformedJson { .. }), "{e}");
    // Unknown record tag on a complete line.
    let mut s = TINY_FULL.to_string();
    s.push_str("{\"foo\":1}\n");
    let e = build(s.as_bytes(), opts_in(dir.path()), dir.path()).unwrap_err();
    assert!(matches!(e, IndexError::UnknownRecord { .. }), "{e}");
}

#[test]
fn positional_windows_split_on_byte_threshold() {
    let dir = TempDir::new("windows");
    let mut opts = opts_in(dir.path());
    opts.window_bytes = 512;
    let (stats, _, idx) = build(TINY_FULL.as_bytes(), opts, dir.path()).unwrap();
    let ws = &stats.positional.windows;
    assert!(ws.len() >= 3, "expected several windows, got {}", ws.len());
    assert_eq!(
        ws.iter().map(|w| w.bytes).sum::<u64>(),
        stats.positional.bytes
    );
    assert_eq!(
        ws.iter().map(|w| w.lines).sum::<u64>(),
        stats.positional.lines
    );
    assert_eq!(
        ws.iter().map(|w| w.decls).sum::<u64>(),
        stats.positional.decls
    );
    assert_eq!(ws[0].index, 0);
    for i in 1..ws.len() {
        assert_eq!(ws[i].start_byte, ws[i - 1].start_byte + ws[i - 1].bytes);
        assert_eq!(ws[i].start_line, ws[i - 1].start_line + ws[i - 1].lines);
    }
    let stored = idx.windows().unwrap();
    assert_eq!(stored, *ws);
}

#[test]
fn multi_run_external_sort_and_lookup() {
    let dir = TempDir::new("runs");
    let n = 1500usize;
    let mut s = String::new();
    s.push_str("{\"meta\":{\"exporter\":{\"name\":\"lean4export\",\"version\":\"3.1.0\"},\"format\":{\"version\":\"3.1.0\"},\"lean\":{\"githash\":\"5045d0056413266e57c625dcd7c365b10e377c52\",\"version\":\"4.34.1\"}}}\n");
    let mut names = Vec::new();
    for i in 0..n {
        let name = format!("DeclWithLongName_{:04}_{}", i, "x".repeat(50));
        names.push(name.clone());
        let id = i as u64 + 1;
        s.push_str(&format!(
            "{{\"in\":{id},\"str\":{{\"pre\":0,\"str\":\"{name}\"}}}}\n"
        ));
    }
    s.push_str("{\"ie\":0,\"sort\":0}\n");
    for (i, name) in names.iter().enumerate() {
        let id = i as u64 + 1;
        let _ = name;
        s.push_str(&format!(
            "{{\"axiom\":{{\"isUnsafe\":false,\"levelParams\":[],\"name\":{id},\"type\":0}}}}\n"
        ));
    }
    let mut opts = opts_in(dir.path());
    opts.entry_chunk_bytes = 64 * 1024;
    let (stats, _, idx) = build(s.as_bytes(), opts, dir.path()).unwrap();
    assert_eq!(stats.positional.decls, n as u64);
    assert_eq!(stats.positional.kinds.axiom, n as u64);
    assert_eq!(stats.positional.name_records, n as u64);
    // Lookup in insertion order (names are not sorted in the stream) and
    // check the reverse mapping.
    for i in (0..n).step_by(37) {
        let loc = idx.lookup(&names[i]).unwrap().unwrap();
        assert_eq!(loc.record as usize, i);
        assert_eq!(loc.kind, DeclKind::Axiom);
        assert_eq!(loc.line, 3 + n as u64 + i as u64);
        assert!(loc.edges.is_empty());
        assert_eq!(idx.primary_name(i as u32).unwrap(), names[i]);
    }
    let entries = idx.name_entries().unwrap();
    assert_eq!(entries.len(), n);
    let mut sorted: Vec<String> = names.clone();
    sorted.sort();
    let got: Vec<String> = entries.into_iter().map(|e| e.0).collect();
    assert_eq!(got, sorted);
}

#[test]
fn record_boundary_and_edges_with_all_mutual_ids() {
    // Two definitions where the second refers to the first and `all` lists self.
    let dir = TempDir::new("edges");
    let mut s = String::new();
    s.push_str("{\"meta\":{\"exporter\":{\"name\":\"lean4export\",\"version\":\"3.1.0\"},\"format\":{\"version\":\"3.1.0\"},\"lean\":{\"githash\":\"5045d0056413266e57c625dcd7c365b10e377c52\",\"version\":\"4.34.1\"}}}\n");
    s.push_str("{\"in\":1,\"str\":{\"pre\":0,\"str\":\"A\"}}\n");
    s.push_str("{\"in\":2,\"str\":{\"pre\":0,\"str\":\"B\"}}\n");
    s.push_str("{\"ie\":0,\"sort\":0}\n");
    s.push_str("{\"const\":{\"name\":1,\"us\":[]},\"ie\":1}\n");
    s.push_str("{\"axiom\":{\"isUnsafe\":false,\"levelParams\":[],\"name\":1,\"type\":0}}\n");
    s.push_str("{\"def\":{\"all\":[2],\"hints\":\"abbrev\",\"levelParams\":[],\"name\":2,\"safety\":\"safe\",\"type\":1,\"value\":1}}\n");
    let (_, _, idx) = build(s.as_bytes(), opts_in(dir.path()), dir.path()).unwrap();
    let b = idx.lookup("B").unwrap().unwrap();
    assert_eq!(b.kind, DeclKind::Def);
    assert_eq!(b.edges, vec![0]);
    let a = idx.lookup("A").unwrap().unwrap();
    assert!(a.edges.is_empty());
}

#[test]
fn capacity_on_tiny_index() {
    let dir = TempDir::new("cap");
    let (_, _, idx) = build(TINY_FULL.as_bytes(), opts_in(dir.path()), dir.path()).unwrap();
    let stats = idx.stats().unwrap();
    let tail = TailProfile::last_window();
    let cap = lean_export_index::calibrate_arena_cap(&stats, 9, 5, &tail).unwrap();
    let model = CapacityModel {
        arena_cap_exprs: cap,
        bytes_per_expr: 48,
        total_decls: 9,
        tail,
    };
    let est = predict(&stats, &model).unwrap();
    assert_eq!(est.covered_decls, 5);
    assert!(!est.feasible);
    assert!(est.excess_exprs > 0);
    let all_model = CapacityModel {
        arena_cap_exprs: u64::MAX / 2,
        bytes_per_expr: 48,
        total_decls: 9,
        tail,
    };
    let all = predict(&stats, &all_model).unwrap();
    assert!(all.feasible);
    assert_eq!(all.covered_decls, 9);
    assert_eq!(all.covered_fraction, 1.0);
}

// ---------------------------------------------------------------------------
// Optional golden tests on the real gln export prefixes (skipped if absent).
// ---------------------------------------------------------------------------

fn prefix_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../m4-scratch")
        .join(name)
}

#[test]
fn golden_1mib_prefix() {
    let path = prefix_path("export-head.ndjson");
    if !path.exists() {
        eprintln!("SKIP golden_1mib_prefix: {} not present", path.display());
        return;
    }
    let file_len = fs::metadata(&path).unwrap().len();
    assert_eq!(file_len, 7_733_248, "unexpected file size");
    let dir = TempDir::new("golden1m");
    let idx_path = dir.path().join("golden1m.idx");
    let file = fs::File::open(&path).unwrap();
    let (stats, summary) = build_index(
        BufReader::with_capacity(256 * 1024, file),
        &idx_path,
        opts_in(dir.path()),
    )
    .unwrap();
    let pos = &stats.positional;
    assert_eq!(pos.bytes, 7_733_248);
    assert_eq!(pos.lines, 148_137);
    assert_eq!(pos.decls, 2_275);
    assert_eq!(pos.kinds.axiom, 3);
    assert_eq!(pos.kinds.def, 953);
    assert_eq!(pos.kinds.thm, 1_143);
    assert_eq!(pos.kinds.opaque, 1);
    assert_eq!(pos.kinds.quot, 4);
    assert_eq!(pos.kinds.inductive, 171);
    assert_eq!(pos.kinds.total(), 2_275);
    assert_eq!(pos.name_records, 13_618);
    assert_eq!(pos.level_records, 87);
    assert_eq!(pos.expr_records, 132_156);
    assert_eq!(pos.meta_records, 1);
    assert_eq!(stats.trailing_partial_bytes, 26);
    assert!(!stats.complete_input);
    assert_eq!(stats.unresolved_const_refs, 0);
    assert_eq!(stats.duplicate_name_entries_skipped, 0);
    let lpd = pos.lines_per_decl().unwrap();
    assert!((lpd - 65.115).abs() < 0.01, "lines/decl {lpd}");
    // Index size budget: <= 5% of the uncompressed prefix.
    assert!(summary.ratio <= 0.05, "index ratio {} > 5%", summary.ratio);
    eprintln!(
        "golden 1MiB: {} decls, {:.3} lines/decl, index {} B ({:.3}%), {:.1} MB/s, elapsed {:.3}s, edge+index",
        pos.decls, lpd, summary.index_bytes, summary.ratio * 100.0, stats.source_mb_per_sec, stats.elapsed_secs
    );

    let idx = Index::open(&idx_path).unwrap();
    let meta = idx.meta();
    assert_eq!(meta.exporter_name, "lean4export");
    assert_eq!(meta.exporter_version, "3.1.0");
    assert_eq!(meta.format_version, "3.1.0");
    assert_eq!(meta.lean_version, "4.34.1");
    assert_eq!(
        meta.lean_githash,
        "5045d0056413266e57c625dcd7c365b10e377c52"
    );
    assert_eq!(idx.header().source_bytes, 7_733_248);
    assert_eq!(idx.header().source_lines, 148_137);
    assert_eq!(idx.header().decl_records, 2_275);
    assert_eq!(idx.digest_hex().len(), 64);

    // Name chain resolution: first three axiom records in source order.
    let mut axioms = Vec::new();
    for ord in 0..idx.record_count() as u32 {
        let r = idx.record(ord).unwrap();
        if r.kind == DeclKind::Axiom {
            axioms.push(idx.primary_name(ord).unwrap());
        }
    }
    assert_eq!(axioms, vec!["propext", "Quot.sound", "Classical.choice"]);
    for n in &axioms {
        let loc = idx.lookup(n).unwrap().unwrap();
        assert_eq!(loc.kind, DeclKind::Axiom);
        assert_eq!(loc.name, *n);
        assert_eq!(loc.role, NameRole::Primary);
    }
    // Lookup through an inductive alias resolves the chain too.
    let and_intro = idx.lookup("And.intro").unwrap().unwrap();
    assert_eq!(and_intro.name, "And");
    assert_eq!(and_intro.role, NameRole::Constructor);
    assert_eq!(and_intro.kind, DeclKind::Inductive);
    let loc = idx.lookup("propext").unwrap().unwrap();
    assert_eq!(loc.line, 16_733);
    assert_eq!(loc.byte_off, 942_994);
    assert_eq!(loc.byte_len, 70);
    assert!(loc.deps > 0);
    // First inductive record is `And` at line 55, record 0.
    let and = idx.record(0).unwrap();
    assert_eq!(and.kind, DeclKind::Inductive);
    assert_eq!(and.line, 55);
    assert_eq!(and.byte_off, 2_654);
    // Windows partition the stream.
    let ws = idx.windows().unwrap();
    assert!(!ws.is_empty());
    assert_eq!(ws.iter().map(|w| w.bytes).sum::<u64>(), 7_733_248);
    assert_eq!(ws.iter().map(|w| w.lines).sum::<u64>(), 148_137);
    assert_eq!(ws.iter().map(|w| w.decls).sum::<u64>(), 2_275);
}

#[test]
fn golden_8mib_prefix() {
    let path = prefix_path("export-head-8MiB.ndjson");
    if !path.exists() {
        eprintln!("SKIP golden_8mib_prefix: {} not present", path.display());
        return;
    }
    let file_len = fs::metadata(&path).unwrap().len();
    assert_eq!(file_len, 62_914_560, "unexpected file size");
    let dir = TempDir::new("golden8m");
    let idx_path = dir.path().join("golden8m.idx");
    let file = fs::File::open(&path).unwrap();
    let (stats, summary) = build_index(
        BufReader::with_capacity(256 * 1024, file),
        &idx_path,
        opts_in(dir.path()),
    )
    .unwrap();
    let pos = &stats.positional;
    assert_eq!(pos.bytes, 62_914_560);
    assert_eq!(pos.lines, 1_191_740);
    assert_eq!(pos.decls, 12_877);
    assert_eq!(pos.kinds.axiom, 3);
    assert_eq!(pos.kinds.def, 3_755);
    assert_eq!(pos.kinds.thm, 8_646);
    assert_eq!(pos.kinds.opaque, 4);
    assert_eq!(pos.kinds.quot, 4);
    assert_eq!(pos.kinds.inductive, 465);
    assert_eq!(pos.kinds.total(), 12_877);
    assert_eq!(pos.name_records, 79_813);
    assert_eq!(pos.level_records, 405);
    assert_eq!(pos.expr_records, 1_098_644);
    assert_eq!(stats.trailing_partial_bytes, 0);
    assert!(stats.complete_input);
    assert_eq!(stats.unresolved_const_refs, 0);
    assert_eq!(stats.duplicate_name_entries_skipped, 0);
    let lpd = pos.lines_per_decl().unwrap();
    assert!((lpd - 92.548).abs() < 0.01, "lines/decl {lpd}");
    let epd = pos.expr_records_per_decl().unwrap();
    assert!((epd - 85.318).abs() < 0.01, "expr/decl {epd}");
    // Goldens from the acceptance sheet.
    assert!(summary.ratio <= 0.05, "index ratio {} > 5%", summary.ratio);
    let rss = stats.peak_rss_bytes;
    eprintln!(
        "golden 8MiB: {} decls, {:.3} lines/decl, index {} B ({:.3}%), {:.1} MB/s, elapsed {:.3}s, peak RSS {:?}",
        pos.decls, lpd, summary.index_bytes, summary.ratio * 100.0, stats.source_mb_per_sec, stats.elapsed_secs, rss
    );
    if let Some(rss) = rss {
        assert!(rss < 64 * 1024 * 1024, "peak RSS {} >= 64 MiB", rss);
    }

    let idx = Index::open(&idx_path).unwrap();
    let meta = idx.meta();
    assert_eq!(meta.exporter_name, "lean4export");
    assert_eq!(meta.exporter_version, "3.1.0");
    assert_eq!(meta.format_version, "3.1.0");
    assert_eq!(meta.lean_version, "4.34.1");
    assert_eq!(
        meta.lean_githash,
        "5045d0056413266e57c625dcd7c365b10e377c52"
    );
    for n in ["propext", "Quot.sound", "Classical.choice"] {
        let loc = idx.lookup(n).unwrap().unwrap();
        assert_eq!(loc.kind, DeclKind::Axiom);
        assert_eq!(loc.name, n);
    }

    // Positional, not one global ratio: per-window density varies strongly.
    let ws = idx.windows().unwrap();
    assert_eq!(ws.len(), 60);
    let ratios: Vec<f64> = ws.iter().filter_map(|w| w.lines_per_decl()).collect();
    let mn = ratios.iter().cloned().fold(f64::INFINITY, f64::min);
    let mx = ratios.iter().cloned().fold(0.0f64, f64::max);
    eprintln!(
        "golden 8MiB windows: {:.1}..{:.1} lines/decl across {} windows",
        mn,
        mx,
        ratios.len()
    );
    assert!(mn < 45.0, "min window density {mn}");
    assert!(mx > 200.0, "max window density {mx}");
    assert_eq!(ws.iter().map(|w| w.bytes).sum::<u64>(), 62_914_560);
    assert_eq!(ws.iter().map(|w| w.lines).sum::<u64>(), 1_191_740);
    assert_eq!(ws.iter().map(|w| w.decls).sum::<u64>(), 12_877);
    // Cumulative 92.5 must not equal any single window ratio.
    assert!(ratios.iter().any(|&r| (r - lpd).abs() > 1.0));

    // Checker-capacity model reproduces con-ron's 69.0% boundary when
    // calibrated to the accepted declaration count, using the anchored
    // tail (audit total lines/bytes) + measured expr-per-line ratio.
    let ratio = pos.expr_records as f64 / pos.lines as f64;
    let tail = TailProfile::anchored(CON_RON_TOTAL_LINES, CON_RON_TOTAL_BYTES, ratio);
    let cal = calibrate_con_ron(
        pos,
        CON_RON_TOTAL_DECLS,
        CON_RON_ACCEPTED_DECLS,
        CON_RON_ACCEPTED_LINES,
        CON_RON_DECLINED_LINES,
        48,
        &tail,
    )
    .unwrap();
    assert_eq!(cal.estimate.covered_decls, 1_598_150);
    let expected_fraction = 1_598_150.0 / 2_314_919.0;
    assert!((cal.estimate.covered_fraction - expected_fraction).abs() < 1e-6);
    assert!((cal.estimate.covered_fraction - 0.69037).abs() < 0.001);
    assert!(!cal.estimate.feasible);
    assert!(cal.arena_cap_low < cal.arena_cap_high);
    assert!(cal.arena_cap_high > 1_000_000_000);
    // Naive last-window extrapolation underestimates the arena cap badly,
    // demonstrating why positional anchoring is required.
    let naive_tail = TailProfile::last_window();
    let naive = calibrate_con_ron(
        pos,
        CON_RON_TOTAL_DECLS,
        CON_RON_ACCEPTED_DECLS,
        CON_RON_ACCEPTED_LINES,
        CON_RON_DECLINED_LINES,
        48,
        &naive_tail,
    )
    .unwrap();
    assert!(naive.arena_cap_for_accepted * 3 < cal.arena_cap_for_accepted);
    // A 2^30-slot arena predicts ~68%: close to the reported 69.0%.
    let model = CapacityModel {
        arena_cap_exprs: 1 << 30,
        bytes_per_expr: 48,
        total_decls: CON_RON_TOTAL_DECLS,
        tail,
    };
    let est = predict(pos, &model).unwrap();
    assert!(
        est.covered_fraction > 0.65 && est.covered_fraction < 0.70,
        "2^30 prediction {}",
        est.covered_fraction
    );
}
// ---------------------------------------------------------------------------
// Regression tests for reviewer-confirmed defects (IE-1..IE-6).
// ---------------------------------------------------------------------------

const META_LINE_IE: &str = r#"{"meta":{"exporter":{"name":"lean4export","version":"3.1.0"},"format":{"version":"3.1.0"},"lean":{"githash":"5045d0056413266e57c625dcd7c365b10e377c52","version":"4.34.1"}}}"#;

fn write_bad_header(
    dir: &Path,
    mutate: impl FnOnce(&mut lean_export_index::IndexHeader),
    tag: &str,
) -> std::path::PathBuf {
    let raw = fs::read(dir.join("test.idx")).unwrap();
    let reserve = lean_export_index::index::HEADER_RESERVE;
    let mut h = lean_export_index::index::decode_header(&raw[..reserve]).unwrap();
    mutate(&mut h);
    let enc = lean_export_index::index::encode_header(&h).unwrap();
    // Pad to the original index length so only the intended structural defect
    // (overflow/overlap/reserve) is exercised, not a coincidental truncation.
    let mut buf = vec![0u8; raw.len().max(reserve)];
    buf[..enc.len()].copy_from_slice(&enc);
    let p = dir.join(format!("bad-{tag}.idx"));
    fs::write(&p, &buf).unwrap();
    p
}

#[test]
fn ie1_header_count_overflow_returns_bad_index() {
    let dir = TempDir::new("ie1");
    let _ = build(TINY_FULL.as_bytes(), opts_in(dir.path()), dir.path()).unwrap();
    // (name_entries + 1) overflows u64 in debug builds unless checked.
    let p = write_bad_header(dir.path(), |h| h.name_entries = u64::MAX, "overflow");
    let err = Index::open(&p).unwrap_err();
    assert!(matches!(err, IndexError::BadIndex(_)), "{err}");
    // decl_records * 4 overflow path too.
    let p2 = write_bad_header(dir.path(), |h| h.decl_records = u64::MAX, "rev-overflow");
    let err2 = Index::open(&p2).unwrap_err();
    assert!(matches!(err2, IndexError::BadIndex(_)), "{err2}");
}

#[test]
fn ie2_header_overlap_and_reserve_offsets_rejected() {
    let dir = TempDir::new("ie2");
    let _ = build(TINY_FULL.as_bytes(), opts_in(dir.path()), dir.path()).unwrap();
    let p = write_bad_header(dir.path(), |h| h.windows_off = 0, "reserve");
    let err = Index::open(&p).unwrap_err();
    assert!(matches!(err, IndexError::BadIndex(_)), "{err}");
    assert!(err.to_string().contains("header reserve"), "{err}");
    let p2 = write_bad_header(dir.path(), |h| h.records_off = h.windows_off, "overlap");
    let err2 = Index::open(&p2).unwrap_err();
    assert!(matches!(err2, IndexError::BadIndex(_)), "{err2}");
    assert!(err2.to_string().contains("overlap"), "{err2}");
}

#[test]
fn ie3_capacity_rejects_zero_and_inconsistent_totals() {
    let dir = TempDir::new("ie3");
    let (_, _, idx) = build(TINY_FULL.as_bytes(), opts_in(dir.path()), dir.path()).unwrap();
    let stats = idx.stats().unwrap();
    let tail = TailProfile::last_window();
    // total_decls == 0 must error (would otherwise emit inf accepted_fraction).
    let err = lean_export_index::calibrate_con_ron(
        &stats,
        0,
        1_598_150,
        1_071_000_000,
        1_285_000_000,
        48,
        &tail,
    )
    .unwrap_err();
    assert!(matches!(err, IndexError::BadIndex(_)), "{err}");
    assert!(err.to_string().contains("total_decls"), "{err}");
    // accepted_decls > total_decls must error.
    let err = lean_export_index::calibrate_con_ron(&stats, 5, 10, 1, 2, 48, &tail).unwrap_err();
    assert!(err.to_string().contains("exceeds"), "{err}");
    // Anchored tail with zero totals must error rather than silently zeroing the tail.
    let zero = TailProfile::anchored(0, 0, 0.5);
    let model = CapacityModel {
        arena_cap_exprs: 1_000_000,
        bytes_per_expr: 48,
        total_decls: 100,
        tail: zero,
    };
    let err = lean_export_index::predict(&stats, &model).unwrap_err();
    assert!(matches!(err, IndexError::BadIndex(_)), "{err}");
    // Anchored totals below the indexed prefix must error.
    let below = TailProfile::anchored(1, 1, 0.5);
    let model2 = CapacityModel {
        arena_cap_exprs: 1_000_000,
        bytes_per_expr: 48,
        total_decls: 100,
        tail: below,
    };
    let err = lean_export_index::predict(&stats, &model2).unwrap_err();
    assert!(matches!(err, IndexError::BadIndex(_)), "{err}");
}

#[test]
fn ie4_json_final_line_without_newline_is_complete_record() {
    let dir = TempDir::new("ie4");
    // A valid-JSON object with an unknown tag and no trailing newline is a
    // complete record: it must be rejected as UnknownRecord (not treated as
    // trailing partial bytes), matching the same line with a newline.
    let mut s = TINY_FULL.to_string();
    s.push_str("{\"bogus\":1}");
    let err = build(s.as_bytes(), opts_in(dir.path()), dir.path()).unwrap_err();
    match err {
        IndexError::UnknownRecord { line, .. } => assert_eq!(line, 40),
        other => panic!("expected UnknownRecord, got {other:?}"),
    }
    // A non-object JSON final line without newline is also a complete record.
    let mut s2 = TINY_FULL.to_string();
    s2.push_str("123");
    let err2 = build(s2.as_bytes(), opts_in(dir.path()), dir.path()).unwrap_err();
    assert!(matches!(err2, IndexError::MalformedJson { .. }), "{err2}");
}

#[test]
fn ie5_blank_lines_skipped_and_physical_line_numbers() {
    let dir = TempDir::new("ie5");
    let mut s = String::new();
    s.push_str(META_LINE_IE);
    s.push('\n');
    s.push_str("{\"in\":1,\"str\":{\"pre\":0,\"str\":\"A\"}}\n");
    s.push('\n'); // blank line at physical line 3
    s.push_str("{\"ie\":0,\"sort\":0}\n");
    s.push_str("{\"axiom\":{\"isUnsafe\":false,\"levelParams\":[],\"name\":1,\"type\":0}}\n");
    let (stats, _, idx) = build(s.as_bytes(), opts_in(dir.path()), dir.path()).unwrap();
    // Blank line skipped: 4 valid records (meta + name + expr + decl).
    assert_eq!(stats.positional.lines, 4);
    assert_eq!(stats.positional.decls, 1);
    // The declaration's reported source line is physical (5), not valid-record (4).
    let loc = idx.lookup("A").unwrap().unwrap();
    assert_eq!(loc.line, 5);
    // A malformed complete line after a blank line cites the physical line number.
    let mut bad = String::new();
    bad.push_str(META_LINE_IE);
    bad.push('\n');
    bad.push('\n'); // blank line at physical line 2
    bad.push_str("{not json}\n"); // malformed at physical line 3
    let err = build(bad.as_bytes(), opts_in(dir.path()), dir.path()).unwrap_err();
    match err {
        IndexError::MalformedJson { line, .. } => assert_eq!(line, 3),
        other => panic!("expected MalformedJson, got {other:?}"),
    }
}

#[test]
fn ie6_malformed_leaf_records_rejected() {
    let dir = TempDir::new("ie6");
    let cases: &[&str] = &[
        "{\"ie\":1,\"bvar\":\"not-an-int\"}\n",
        "{\"ie\":1,\"bvar\":-1}\n",
        "{\"ie\":1,\"natVal\":\"not-an-int\"}\n",
        "{\"ie\":1,\"strVal\":123}\n",
        "{\"ie\":1,\"sort\":\"x\"}\n",
    ];
    for (i, leaf) in cases.iter().enumerate() {
        let mut s = String::new();
        s.push_str(META_LINE_IE);
        s.push('\n');
        s.push_str("{\"ie\":0,\"sort\":0}\n");
        s.push_str(leaf);
        let err = build(s.as_bytes(), opts_in(dir.path()), dir.path()).unwrap_err();
        assert!(
            matches!(err, IndexError::MalformedExpr { .. }),
            "case {i} ({leaf:?}): expected MalformedExpr, got {err:?}"
        );
    }
    // A well-formed leaf still parses (regression guard for the valid shapes).
    let mut ok = String::new();
    ok.push_str(META_LINE_IE);
    ok.push('\n');
    ok.push_str("{\"ie\":0,\"sort\":0}\n");
    ok.push_str("{\"ie\":1,\"bvar\":0}\n");
    ok.push_str("{\"ie\":2,\"natVal\":\"7\"}\n");
    ok.push_str("{\"ie\":3,\"strVal\":\"hi\"}\n");
    let (stats, _, _) = build(ok.as_bytes(), opts_in(dir.path()), dir.path()).unwrap();
    assert_eq!(stats.positional.expr_records, 4);
}
