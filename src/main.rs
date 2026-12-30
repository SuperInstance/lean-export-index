//! Command-line interface for `lean-export-index`.
#![forbid(unsafe_code)]

use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::process::ExitCode;

use lean_export_index as lei;
use lei::{BuildOptions, CapacityModel, Index, TailProfile};

fn install_broken_pipe_hook() {
    // A downstream consumer (e.g. `... | head -c 1`) can close stdout before we
    // finish printing; `println!`/`print!` then panic with a BrokenPipe error,
    // which would otherwise surface as a panic exit (rc 101). Exit quietly (0)
    // on a broken pipe and keep the normal panic behaviour for everything else.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let lower = info.to_string().to_ascii_lowercase();
        if lower.contains("broken pipe") || lower.contains("failed printing to stdout") {
            std::process::exit(0);
        }
        default_hook(info);
    }));
}

fn usage() -> &'static str {
    "lean-export-index 0.1.0 — lean4export 3.1.0 NDJSON index/stats/capacity\n\n\
USAGE:\n  \
  lean-export-index scan <input.ndjson> [--index <out.idx>] [--window-bytes N]\n                      \
       [--tmp DIR] [--entry-chunk-bytes N] [--json] [--no-windows]\n  \
  lean-export-index stats <index.idx> [--windows] [--json]\n  \
  lean-export-index lookup <index.idx> <name> [--json]\n  \
  lean-export-index capacity <index.idx> [--con-ron | --arena-cap-exprs N | --cover-decls N]\n                      \
       [--total-decls N] [--bytes-per-expr N] [--tail prefix|anchored]\n                      \
       [--total-lines N] [--total-bytes N] [--json]\n"
}

fn main() -> ExitCode {
    install_broken_pipe_hook();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        print!("{}", usage());
        return ExitCode::SUCCESS;
    }
    if args[0] == "--version" {
        println!("lean-export-index {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    match run(&args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn run(args: &[String]) -> Result<ExitCode, lei::IndexError> {
    match args[0].as_str() {
        "scan" => cmd_scan(&args[1..]),
        "stats" => cmd_stats(&args[1..]),
        "lookup" => cmd_lookup(&args[1..]),
        "capacity" => cmd_capacity(&args[1..]),
        other => {
            eprintln!("unknown subcommand {other:?}\n\n{}", usage());
            Ok(ExitCode::from(2))
        }
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn take_value(args: &[String], i: &mut usize, flag: &str) -> Result<String, lei::IndexError> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| lei::IndexError::BadIndex(format!("missing value for {flag}")))
}

fn cmd_scan(args: &[String]) -> Result<ExitCode, lei::IndexError> {
    if args.is_empty() {
        eprintln!("{}", usage());
        return Ok(ExitCode::from(2));
    }
    let input = PathBuf::from(&args[0]);
    let mut index_path: Option<PathBuf> = None;
    let mut opts = BuildOptions::default();
    let mut json = false;
    let mut print_windows = true;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--index" => {
                index_path = Some(PathBuf::from(take_value(args, &mut i, "--index")?));
            }
            "--window-bytes" => {
                let v = take_value(args, &mut i, "--window-bytes")?;
                opts.window_bytes = v
                    .parse::<u64>()
                    .map_err(|_| lei::IndexError::BadIndex("bad --window-bytes".into()))?
                    .max(1);
            }
            "--tmp" => {
                opts.tmp_dir = Some(PathBuf::from(take_value(args, &mut i, "--tmp")?));
            }
            "--entry-chunk-bytes" => {
                let v = take_value(args, &mut i, "--entry-chunk-bytes")?;
                opts.entry_chunk_bytes = v
                    .parse::<usize>()
                    .map_err(|_| lei::IndexError::BadIndex("bad --entry-chunk-bytes".into()))?;
            }
            "--json" => json = true,
            "--no-windows" => print_windows = false,
            other => {
                eprintln!("unknown scan flag {other}\n\n{}", usage());
                return Ok(ExitCode::from(2));
            }
        }
        i += 1;
    }
    let reader = BufReader::with_capacity(256 * 1024, File::open(&input)?);
    let (stats, summary) = match &index_path {
        Some(p) => {
            let (s, sum) = lei::build_index(reader, p, opts)?;
            (s, Some(sum))
        }
        None => (lei::scan_reader(reader, opts)?, None),
    };
    let pos = &stats.positional;
    if json {
        let mut s = String::new();
        s.push('{');
        s.push_str(&format!(
            "\"bytes\":{},\"lines\":{},\"decls\":{},",
            pos.bytes, pos.lines, pos.decls
        ));
        s.push_str(&format!(
            "\"kinds\":{{\"axiom\":{},\"def\":{},\"thm\":{},\"opaque\":{},\"quot\":{},\"inductive\":{}}},",
            pos.kinds.axiom, pos.kinds.def, pos.kinds.thm, pos.kinds.opaque, pos.kinds.quot, pos.kinds.inductive
        ));
        s.push_str(&format!(
            "\"name_records\":{},\"level_records\":{},\"expr_records\":{},\"meta_records\":{},",
            pos.name_records, pos.level_records, pos.expr_records, pos.meta_records
        ));
        s.push_str(&format!(
            "\"trailing_partial_bytes\":{},\"complete_input\":{},\"max_line_bytes\":{},",
            stats.trailing_partial_bytes, stats.complete_input, stats.max_line_bytes
        ));
        s.push_str(&format!(
            "\"unresolved_const_refs\":{},\"duplicate_name_entries_skipped\":{},",
            stats.unresolved_const_refs, stats.duplicate_name_entries_skipped
        ));
        s.push_str(&format!(
            "\"elapsed_secs\":{:.6},\"source_mb_per_sec\":{:.3},\"peak_rss_bytes\":{},",
            stats.elapsed_secs,
            stats.source_mb_per_sec,
            stats
                .peak_rss_bytes
                .map(|v| v.to_string())
                .unwrap_or_else(|| "null".into())
        ));
        if let Some(m) = &index_path {
            s.push_str(&format!(
                "\"index_path\":{},",
                json_escape(&m.to_string_lossy())
            ));
        }
        if let Some(sum) = &summary {
            s.push_str(&format!(
                "\"index_bytes\":{},\"index_ratio\":{:.8},\"name_entries\":{},",
                sum.index_bytes, sum.ratio, sum.name_entries
            ));
        }
        s.push_str("\"windows\":[");
        for (wi, w) in pos.windows.iter().enumerate() {
            if wi > 0 {
                s.push(',');
            }
            s.push_str(&format!(
                "{{\"index\":{},\"start_line\":{},\"start_byte\":{},\"bytes\":{},\"lines\":{},\"decls\":{},\"lines_per_decl\":{},\"exprs_per_decl\":{}}}",
                w.index,
                w.start_line,
                w.start_byte,
                w.bytes,
                w.lines,
                w.decls,
                fmt_opt(w.lines_per_decl()),
                fmt_opt(w.exprs_per_decl())
            ));
        }
        s.push_str("]}");
        println!("{s}");
    } else {
        print_scan_human(&stats, summary.as_ref(), &index_path, print_windows);
    }
    Ok(ExitCode::SUCCESS)
}

fn fmt_opt(v: Option<f64>) -> String {
    match v {
        Some(x) => format!("{x:.3}"),
        None => "null".to_string(),
    }
}

fn print_scan_human(
    stats: &lei::ScanStats,
    summary: Option<&lei::WriteSummary>,
    index_path: &Option<PathBuf>,
    print_windows: bool,
) {
    let pos = &stats.positional;
    println!("bytes: {}", pos.bytes);
    println!("lines: {} (valid JSON records incl. meta)", pos.lines);
    println!(
        "trailing partial bytes: {}  complete input: {}  max line bytes: {}",
        stats.trailing_partial_bytes, stats.complete_input, stats.max_line_bytes
    );
    println!("declaration records: {}", pos.decls);
    println!(
        "decl kinds: axiom {}  def {}  thm {}  opaque {}  quot {}  inductive {}",
        pos.kinds.axiom,
        pos.kinds.def,
        pos.kinds.thm,
        pos.kinds.opaque,
        pos.kinds.quot,
        pos.kinds.inductive
    );
    println!(
        "records: name {}  level {}  expr {}  meta {}",
        pos.name_records, pos.level_records, pos.expr_records, pos.meta_records
    );
    if let Some(lpd) = pos.lines_per_decl() {
        println!("lines/decl (cumulative): {lpd:.3}");
    }
    if let Some(epd) = pos.expr_records_per_decl() {
        println!("expr records/decl (cumulative): {epd:.3}");
    }
    println!(
        "unresolved const refs: {}  duplicate name entries skipped: {}",
        stats.unresolved_const_refs, stats.duplicate_name_entries_skipped
    );
    println!(
        "elapsed: {:.3} s  throughput: {:.2} MB/s (decimal) = {:.2} MiB/s",
        stats.elapsed_secs,
        stats.source_mb_per_sec,
        stats.source_mb_per_sec * 1_000_000.0 / 1_048_576.0
    );
    if let Some(rss) = stats.peak_rss_bytes {
        println!("peak RSS: {:.2} MB ({rss} bytes)", rss as f64 / 1_000_000.0);
    }
    if print_windows {
        println!("windows (window_bytes={}):", stats.window_bytes);
        println!(
            "  idx  start_line  start_byte     bytes     lines  decls  lines/decl  exprs/decl"
        );
        for w in &pos.windows {
            println!(
                "  {:>3}  {:>10}  {:>10}  {:>9}  {:>7}  {:>5}  {:>10}  {:>10}",
                w.index,
                w.start_line,
                w.start_byte,
                w.bytes,
                w.lines,
                w.decls,
                w.lines_per_decl()
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "-".into()),
                w.exprs_per_decl()
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "-".into()),
            );
        }
    }
    if let (Some(p), Some(sum)) = (index_path, summary) {
        println!(
            "index written: {} ({} bytes, {:.3}% of source, {} name entries)",
            p.display(),
            sum.index_bytes,
            sum.ratio * 100.0,
            sum.name_entries
        );
    }
}

fn cmd_stats(args: &[String]) -> Result<ExitCode, lei::IndexError> {
    if args.is_empty() {
        eprintln!("{}", usage());
        return Ok(ExitCode::from(2));
    }
    let path = PathBuf::from(&args[0]);
    let mut windows = false;
    let mut json = false;
    for a in &args[1..] {
        match a.as_str() {
            "--windows" => windows = true,
            "--json" => json = true,
            other => {
                eprintln!("unknown stats flag {other}\n\n{}", usage());
                return Ok(ExitCode::from(2));
            }
        }
    }
    let idx = Index::open(&path)?;
    let h = idx.header();
    let st = idx.stats()?;
    if json {
        let mut s = String::new();
        s.push('{');
        s.push_str(&format!(
            "\"magic\":\"LEXPIDX\",\"format_version\":{},\"index_bytes\":{},",
            h.format_version,
            std::fs::metadata(&path)?.len()
        ));
        s.push_str(&format!(
            "\"source_bytes\":{},\"source_lines\":{},\"decl_records\":{},",
            h.source_bytes, h.source_lines, h.decl_records
        ));
        s.push_str(&format!(
            "\"complete_input\":{},\"trailing_partial_bytes\":{},",
            h.complete_input, h.trailing_partial_bytes
        ));
        s.push_str(&format!(
            "\"kinds\":{{\"axiom\":{},\"def\":{},\"thm\":{},\"opaque\":{},\"quot\":{},\"inductive\":{}}},",
            h.kinds.axiom, h.kinds.def, h.kinds.thm, h.kinds.opaque, h.kinds.quot, h.kinds.inductive
        ));
        s.push_str(&format!(
            "\"name_records\":{},\"level_records\":{},\"expr_records\":{},\"name_entries\":{},",
            h.name_records, h.level_records, h.expr_records, h.name_entries
        ));
        s.push_str(&format!(
            "\"window_bytes\":{},\"window_count\":{},\"checkpoint_stride\":{},\"unresolved_const_refs\":{},",
            h.window_bytes, h.window_count, h.checkpoint_stride, h.unresolved_const_refs
        ));
        s.push_str(&format!(
            "\"digest_sha256\":{},",
            json_escape(&idx.digest_hex())
        ));
        s.push_str(&format!(
            "\"meta\":{{\"exporter\":{},\"exporter_version\":{},\"format\":{},\"lean_version\":{},\"lean_githash\":{},\"schema_exact\":{}}},",
            json_escape(&h.meta.exporter_name),
            json_escape(&h.meta.exporter_version),
            json_escape(&h.meta.format_version),
            json_escape(&h.meta.lean_version),
            json_escape(&h.meta.lean_githash),
            h.meta.schema_exact
        ));
        if let Some(lpd) = st.lines_per_decl() {
            s.push_str(&format!("\"lines_per_decl\":{lpd:.6},"));
        }
        s.push_str("\"windows\":[");
        for (i, w) in st.windows.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&format!(
                "{{\"index\":{},\"start_line\":{},\"start_byte\":{},\"bytes\":{},\"lines\":{},\"decls\":{},\"lines_per_decl\":{},\"exprs_per_decl\":{}}}",
                w.index, w.start_line, w.start_byte, w.bytes, w.lines, w.decls,
                fmt_opt(w.lines_per_decl()), fmt_opt(w.exprs_per_decl())
            ));
        }
        s.push_str("]}");
        println!("{s}");
        return Ok(ExitCode::SUCCESS);
    }
    println!("index: {}", path.display());
    println!(
        "index format: v{}, magic LEXPIDX, checkpoint stride {}",
        h.format_version, h.checkpoint_stride
    );
    println!(
        "source: {} bytes, {} lines, {} declarations{}",
        h.source_bytes,
        h.source_lines,
        h.decl_records,
        if h.complete_input {
            String::new()
        } else {
            format!(
                " (truncated prefix: {} trailing partial bytes)",
                h.trailing_partial_bytes
            )
        }
    );
    println!("source sha256: {}", idx.digest_hex());
    println!(
        "meta: exporter {} {}  format {}  lean {} githash {}",
        h.meta.exporter_name,
        h.meta.exporter_version,
        h.meta.format_version,
        h.meta.lean_version,
        h.meta.lean_githash
    );
    println!(
        "decl kinds: axiom {}  def {}  thm {}  opaque {}  quot {}  inductive {}",
        h.kinds.axiom, h.kinds.def, h.kinds.thm, h.kinds.opaque, h.kinds.quot, h.kinds.inductive
    );
    println!(
        "records: name {}  level {}  expr {}  meta {}  name entries {}",
        h.name_records, h.level_records, h.expr_records, h.meta_records, h.name_entries
    );
    if let Some(lpd) = st.lines_per_decl() {
        println!("lines/decl (cumulative): {lpd:.3}");
    }
    if let Some(epd) = st.expr_records_per_decl() {
        println!("expr records/decl (cumulative): {epd:.3}");
    }
    println!("unresolved const refs: {}", h.unresolved_const_refs);
    println!(
        "windows: {} of {} bytes each",
        h.window_count, h.window_bytes
    );
    let hdr_bytes = lean_export_index::index::HEADER_RESERVE;
    println!(
        "sections: header {} B, windows {} B, checkpoints {} B, records {} B, names_dir {} B, names_meta {} B, names_blob {} B, rev {} B (sum {} B)",
        hdr_bytes,
        h.windows_len,
        h.checkpoints_len,
        h.records_len,
        h.names_dir_len,
        h.names_meta_len,
        h.names_blob_len,
        h.rev_len,
        hdr_bytes as u64 + h.windows_len + h.checkpoints_len + h.records_len + h.names_dir_len + h.names_meta_len + h.names_blob_len + h.rev_len
    );
    if windows {
        println!(
            "  idx  start_line  start_byte     bytes     lines  decls  lines/decl  exprs/decl"
        );
        for w in &st.windows {
            println!(
                "  {:>3}  {:>10}  {:>10}  {:>9}  {:>7}  {:>5}  {:>10}  {:>10}",
                w.index,
                w.start_line,
                w.start_byte,
                w.bytes,
                w.lines,
                w.decls,
                w.lines_per_decl()
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "-".into()),
                w.exprs_per_decl()
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "-".into()),
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_lookup(args: &[String]) -> Result<ExitCode, lei::IndexError> {
    if args.is_empty() {
        eprintln!("{}", usage());
        return Ok(ExitCode::from(2));
    }
    let path = PathBuf::from(&args[0]);
    let mut name: Option<String> = None;
    let mut json = false;
    let mut show_edges = true;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "--no-edges" => show_edges = false,
            other => {
                if name.is_none() {
                    name = Some(other.to_string());
                } else {
                    eprintln!("unexpected argument {other}\n\n{}", usage());
                    return Ok(ExitCode::from(2));
                }
            }
        }
        i += 1;
    }
    let name = match name {
        Some(n) => n,
        None => {
            eprintln!("{}", usage());
            return Ok(ExitCode::from(2));
        }
    };
    let idx = Index::open(&path)?;
    match idx.lookup(&name)? {
        None => {
            if json {
                println!("{{\"found\":false,\"lookup_name\":{}}}", json_escape(&name));
            } else {
                println!("not found: {name}");
            }
            Ok(ExitCode::from(2))
        }
        Some(loc) => {
            if json {
                let mut s = String::new();
                s.push('{');
                s.push_str("\"found\":true,");
                s.push_str(&format!(
                    "\"name\":{},\"lookup_name\":{},",
                    json_escape(&loc.name),
                    json_escape(&loc.lookup_name)
                ));
                s.push_str(&format!(
                    "\"record\":{},\"kind\":\"{}\",\"role\":\"{}\",",
                    loc.record,
                    loc.kind.as_str(),
                    loc.role.as_str()
                ));
                s.push_str(&format!(
                    "\"line\":{},\"byte_off\":{},\"byte_len\":{},",
                    loc.line, loc.byte_off, loc.byte_len
                ));
                s.push_str(&format!(
                    "\"type_expr\":{},\"value_expr\":{},",
                    loc.type_expr
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "null".into()),
                    loc.value_expr
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "null".into())
                ));
                s.push_str(&format!("\"deps\":{},\"edges\":[", loc.deps));
                for (ei, e) in loc.edges.iter().enumerate() {
                    if ei > 0 {
                        s.push(',');
                    }
                    s.push_str(&e.to_string());
                }
                s.push_str("],\"edge_names\":[");
                for (ei, e) in loc.edges.iter().enumerate() {
                    if ei > 0 {
                        s.push(',');
                    }
                    let pn = idx.primary_name(*e)?;
                    s.push_str(&json_escape(&pn));
                }
                s.push_str("]}");
                println!("{s}");
            } else {
                println!("name: {}", loc.name);
                if loc.lookup_name != loc.name {
                    println!("lookup name: {}", loc.lookup_name);
                }
                println!(
                    "record: {}  kind: {}  role: {}",
                    loc.record,
                    loc.kind.as_str(),
                    loc.role.as_str()
                );
                println!(
                    "line: {}  byte offset: {}  byte length: {}",
                    loc.line, loc.byte_off, loc.byte_len
                );
                println!(
                    "type expr: {}  value expr: {}",
                    loc.type_expr
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "-".into()),
                    loc.value_expr
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "-".into())
                );
                println!("dependency edges: {}", loc.deps);
                if show_edges {
                    for e in &loc.edges {
                        let pn = idx.primary_name(*e)?;
                        println!("  -> {} ({})", pn, e);
                    }
                }
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn cmd_capacity(args: &[String]) -> Result<ExitCode, lei::IndexError> {
    if args.is_empty() {
        eprintln!("{}", usage());
        return Ok(ExitCode::from(2));
    }
    let path = PathBuf::from(&args[0]);
    let mut con_ron = false;
    let mut arena_cap: Option<u64> = None;
    let mut cover_decls: Option<u64> = None;
    let mut total_decls: Option<u64> = None;
    let mut bytes_per_expr: u64 = 48;
    let mut tail_mode: Option<String> = None;
    let mut total_lines: Option<u64> = None;
    let mut total_bytes: Option<u64> = None;
    let mut json = false;
    let mut i = 1;
    let parse_u64 = |v: String, flag: &str| -> Result<u64, lei::IndexError> {
        v.parse::<u64>()
            .map_err(|_| lei::IndexError::BadIndex(format!("bad {flag}")))
    };
    while i < args.len() {
        match args[i].as_str() {
            "--con-ron" => con_ron = true,
            "--arena-cap-exprs" => {
                arena_cap = Some(parse_u64(
                    take_value(args, &mut i, "--arena-cap-exprs")?,
                    "--arena-cap-exprs",
                )?)
            }
            "--cover-decls" => {
                cover_decls = Some(parse_u64(
                    take_value(args, &mut i, "--cover-decls")?,
                    "--cover-decls",
                )?)
            }
            "--total-decls" => {
                total_decls = Some(parse_u64(
                    take_value(args, &mut i, "--total-decls")?,
                    "--total-decls",
                )?)
            }
            "--bytes-per-expr" => {
                bytes_per_expr = parse_u64(
                    take_value(args, &mut i, "--bytes-per-expr")?,
                    "--bytes-per-expr",
                )?
            }
            "--tail" => tail_mode = Some(take_value(args, &mut i, "--tail")?),
            "--total-lines" => {
                total_lines = Some(parse_u64(
                    take_value(args, &mut i, "--total-lines")?,
                    "--total-lines",
                )?)
            }
            "--total-bytes" => {
                total_bytes = Some(parse_u64(
                    take_value(args, &mut i, "--total-bytes")?,
                    "--total-bytes",
                )?)
            }
            "--json" => json = true,
            other => {
                eprintln!("unknown capacity flag {other}\n\n{}", usage());
                return Ok(ExitCode::from(2));
            }
        }
        i += 1;
    }
    if total_decls == Some(0) {
        return Err(lei::IndexError::BadIndex(
            "--total-decls must be greater than zero".into(),
        ));
    }
    let idx = Index::open(&path)?;
    let stats = idx.stats()?;
    let ratio = if stats.lines == 0 {
        0.0
    } else {
        stats.expr_records as f64 / stats.lines as f64
    };
    let tail = match tail_mode.as_deref() {
        Some("prefix") => TailProfile::last_window(),
        Some("anchored") => {
            let l = total_lines.or(if con_ron {
                Some(lei::capacity::CON_RON_TOTAL_LINES)
            } else {
                None
            });
            let b = total_bytes.or(if con_ron {
                Some(lei::capacity::CON_RON_TOTAL_BYTES)
            } else {
                None
            });
            match (l, b) {
                (Some(l), Some(b)) => TailProfile::anchored(l, b, ratio),
                _ => {
                    eprintln!(
                        "--tail anchored requires --total-lines and --total-bytes (or --con-ron)"
                    );
                    return Ok(ExitCode::from(2));
                }
            }
        }
        None => {
            if con_ron {
                TailProfile::anchored(
                    total_lines.unwrap_or(lei::capacity::CON_RON_TOTAL_LINES),
                    total_bytes.unwrap_or(lei::capacity::CON_RON_TOTAL_BYTES),
                    ratio,
                )
            } else if let (Some(l), Some(b)) = (total_lines, total_bytes) {
                TailProfile::anchored(l, b, ratio)
            } else {
                TailProfile::last_window()
            }
        }
        Some(other) => {
            eprintln!("unknown --tail mode {other:?} (use prefix or anchored)");
            return Ok(ExitCode::from(2));
        }
    };
    if con_ron {
        let cal = lei::calibrate_con_ron(
            &stats,
            total_decls.unwrap_or(lei::capacity::CON_RON_TOTAL_DECLS),
            lei::capacity::CON_RON_ACCEPTED_DECLS,
            lei::capacity::CON_RON_ACCEPTED_LINES,
            lei::capacity::CON_RON_DECLINED_LINES,
            bytes_per_expr,
            &tail,
        )?;
        if json {
            let e = &cal.estimate;
            println!(
                "{{\"total_decls\":{},\"accepted_decls\":{},\"accepted_fraction\":{:.8},\"arena_cap_for_accepted\":{},\"predicted_covered_decls\":{},\"predicted_covered_fraction\":{:.8},\"predicted_feasible\":{},\"total_required_exprs\":{},\"arena_cap_low\":{},\"arena_cap_high\":{},\"arena_bytes_low\":{},\"arena_bytes_high\":{},\"decls_at_declined_lines\":{:.1},\"tail_exprs_per_decl\":{:.6},\"tail_lines_per_decl\":{:.6},\"tail_bytes_per_decl\":{:.6},\"indexed_decls\":{},\"bytes_per_expr\":{}}}",
                cal.total_decls, cal.accepted_decls, cal.accepted_fraction, cal.arena_cap_for_accepted,
                e.covered_decls, e.covered_fraction, e.feasible, e.total_required_exprs,
                cal.arena_cap_low, cal.arena_cap_high, cal.arena_bytes_low, cal.arena_bytes_high,
                cal.decls_at_declined_lines, cal.tail.tail_exprs_per_decl, cal.tail.tail_lines_per_decl,
                cal.tail.tail_bytes_per_decl, cal.tail.indexed_decls, bytes_per_expr
            );
        } else {
            let e = &cal.estimate;
            println!("con-ron boundary model (audit-reported facts are external inputs; con-ron internals not inspected)");
            println!(
                "  total declarations: {}   reported accepted: {} ({:.3}%)",
                cal.total_decls,
                cal.accepted_decls,
                cal.accepted_fraction * 100.0
            );
            println!(
                "  reported accepted lines: {}   declined at lines: {}",
                cal.accepted_lines_reported, cal.declined_lines_reported
            );
            println!("  tail assumption: expr/decl {:.3}, lines/decl {:.3}, bytes/decl {:.1} over {} tail decls ({} indexed)", cal.tail.tail_exprs_per_decl, cal.tail.tail_lines_per_decl, cal.tail.tail_bytes_per_decl, cal.tail.tail_decls, cal.tail.indexed_decls);
            println!(
                "  calibrated arena cap for the accepted boundary: {} expr slots",
                cal.arena_cap_for_accepted
            );
            println!("  forward prediction at that cap: covered {} decls = {:.3}%  feasible={}  (boundary: {})", e.covered_decls, e.covered_fraction * 100.0, e.feasible, if e.boundary_in_tail { "tail" } else { "indexed windows" });
            println!(
                "  projected total required exprs: {}  excess over cap: {}",
                e.total_required_exprs, e.excess_exprs
            );
            println!("  prefix bracket from tested lines: declined at {:.1} decls -> arena cap in [{} , {}] expr slots", cal.decls_at_declined_lines, cal.arena_cap_low, cal.arena_cap_high);
            println!(
                "  at {} bytes/expr that bracket is [{:.2} GB , {:.2} GB]",
                bytes_per_expr,
                cal.arena_bytes_low as f64 / 1e9,
                cal.arena_bytes_high as f64 / 1e9
            );
            let line_low = (cal.accepted_lines_reported as f64 * ratio).ceil() as u64;
            let line_high = (cal.declined_lines_reported as f64 * ratio).ceil() as u64;
            println!(
                "  line-anchored expr bracket (expr/line {:.4}): [{} , {}] expr slots",
                ratio, line_low, line_high
            );
            if cal.decls_at_declined_lines >= cal.total_decls as f64 {
                println!("  WARNING: this tail extrapolation does not even reach the declined-lines prefix; use anchored mode for a meaningful bracket.");
            }
            println!("  NOTE: the boundary is only bracketed by the two tested prefixes (accepted at 1.071e9 lines, declined at 1.285e9); 69.0% is the accepted lower bound, not an exact cutoff.");
        }
        return Ok(ExitCode::SUCCESS);
    }
    let total = total_decls.unwrap_or(idx.record_count());
    if let Some(cover) = cover_decls {
        if cover > total {
            return Err(lei::IndexError::BadIndex(format!(
                "--cover-decls {cover} exceeds --total-decls {total}"
            )));
        }
    }
    if let Some(cap) = arena_cap {
        let model = CapacityModel {
            arena_cap_exprs: cap,
            bytes_per_expr,
            total_decls: total,
            tail,
        };
        let est = lei::predict(&stats, &model)?;
        print_estimate(&est, json);
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(cover) = cover_decls {
        let cap = lei::calibrate_arena_cap(&stats, total, cover, &tail)?;
        let model = CapacityModel {
            arena_cap_exprs: cap,
            bytes_per_expr,
            total_decls: total,
            tail,
        };
        let est = lei::predict(&stats, &model)?;
        if !json {
            println!("calibrated arena cap for {cover} decls: {cap} expr slots");
        }
        print_estimate(&est, json);
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!(
        "specify --con-ron, --arena-cap-exprs N or --cover-decls N\n\n{}",
        usage()
    );
    Ok(ExitCode::from(2))
}

fn print_estimate(est: &lei::CapacityEstimate, json: bool) {
    if json {
        println!(
            "{{\"arena_cap_exprs\":{},\"arena_bytes\":{},\"bytes_per_expr\":{},\"total_decls\":{},\"covered_decls\":{},\"covered_fraction\":{:.8},\"covered_lines\":{},\"covered_bytes\":{},\"total_required_exprs\":{},\"total_required_lines\":{},\"total_required_bytes\":{},\"excess_exprs\":{},\"feasible\":{},\"boundary_window\":{},\"boundary_in_tail\":{},\"tail_exprs_per_decl\":{:.6},\"tail_lines_per_decl\":{:.6},\"tail_bytes_per_decl\":{:.6}}}",
            est.arena_cap_exprs, est.arena_bytes, est.bytes_per_expr, est.total_decls, est.covered_decls, est.covered_fraction,
            est.covered_lines, est.covered_bytes, est.total_required_exprs, est.total_required_lines, est.total_required_bytes,
            est.excess_exprs, est.feasible, est.boundary_window.map(|v| v.to_string()).unwrap_or_else(|| "null".into()), est.boundary_in_tail,
            est.tail.tail_exprs_per_decl, est.tail.tail_lines_per_decl, est.tail.tail_bytes_per_decl
        );
    } else {
        println!(
            "arena cap: {} expr slots ({} bytes at {} B/expr)",
            est.arena_cap_exprs, est.arena_bytes, est.bytes_per_expr
        );
        println!(
            "covered: {} / {} decls = {:.3}%  feasible={}",
            est.covered_decls,
            est.total_decls,
            est.covered_fraction * 100.0,
            est.feasible
        );
        println!(
            "covered lines: {}  covered bytes: {}",
            est.covered_lines, est.covered_bytes
        );
        println!(
            "total required exprs: {}  excess over cap: {}",
            est.total_required_exprs, est.excess_exprs
        );
        println!(
            "tail assumption: expr/decl {:.3}, lines/decl {:.3}, bytes/decl {:.1}",
            est.tail.tail_exprs_per_decl,
            est.tail.tail_lines_per_decl,
            est.tail.tail_bytes_per_decl
        );
        println!(
            "boundary: {}",
            if est.boundary_in_tail {
                "tail".to_string()
            } else {
                format!("{:?}", est.boundary_window)
            }
        );
    }
}
