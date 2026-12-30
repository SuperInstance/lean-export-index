//! Checker-capacity model over positional windows.
//!
//! Model: a checker allocates one expression-constructor slot per expression
//! record it consumes, in a fixed arena of `arena_cap_exprs` slots, and never
//! frees them during a run. Declaration `i` is checked if the cumulative
//! expression count up to it fits in the arena. This reproduces con-ron's
//! behaviour (it accepted a prefix and declined with
//! `declined: arena: expr constructor at capacity`), but the exact internals
//! of con-ron are not inspected here: it is a predictive model, not a claim
//! about con-ron's source.
//!
//! The profile is positional: indexed windows supply per-window
//! expr/line/byte rates (in declaration order). Beyond the indexed prefix the
//! tail is extrapolated either from the last window (naive; wrong for a
//! short prefix because declaration density grows strongly with position) or
//! anchored to known full-export totals (lines, bytes) with an expr-per-line
//! ratio measured on the indexed part.

use crate::error::IndexError;
use crate::index::Index;
use crate::types::{PositionalStats, WindowStats};

/// Audit-reported full-export facts for con-ron (Sutherland audit page,
/// 2026-12-29 15:31 UTC). These are external inputs, not measured by this
/// crate on the full stream (which is blocked).
pub const CON_RON_TOTAL_DECLS: u64 = 2_314_919;
pub const CON_RON_ACCEPTED_DECLS: u64 = 1_598_150;
pub const CON_RON_ACCEPTED_LINES: u64 = 1_071_000_000;
pub const CON_RON_DECLINED_LINES: u64 = 1_285_000_000;
pub const CON_RON_TOTAL_LINES: u64 = 1_714_615_667;
pub const CON_RON_TOTAL_BYTES: u64 = 99_741_333_546;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TailAnchor {
    pub total_lines: u64,
    pub total_bytes: u64,
    pub expr_per_line_ratio: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TailProfile {
    /// Multipliers applied to the extrapolated tail rates.
    pub expr_per_decl_scale: f64,
    pub line_per_decl_scale: f64,
    pub byte_per_decl_scale: f64,
    /// If present, anchor tail line/byte rates to the full-export totals and
    /// derive tail expr/decl from the measured expr-per-line ratio.
    pub anchor: Option<TailAnchor>,
}

impl TailProfile {
    /// Naive extrapolation: continue at the last indexed window's rates.
    pub fn last_window() -> Self {
        TailProfile {
            expr_per_decl_scale: 1.0,
            line_per_decl_scale: 1.0,
            byte_per_decl_scale: 1.0,
            anchor: None,
        }
    }

    /// Anchor the tail so the full export reaches `total_lines` / `total_bytes`.
    pub fn anchored(total_lines: u64, total_bytes: u64, expr_per_line_ratio: f64) -> Self {
        TailProfile {
            expr_per_decl_scale: 1.0,
            line_per_decl_scale: 1.0,
            byte_per_decl_scale: 1.0,
            anchor: Some(TailAnchor {
                total_lines,
                total_bytes,
                expr_per_line_ratio,
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TailMetrics {
    pub tail_decls: u64,
    pub tail_exprs_per_decl: f64,
    pub tail_lines_per_decl: f64,
    pub tail_bytes_per_decl: f64,
    pub indexed_decls: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Block {
    decls: u64,
    exprs: f64,
    lines: f64,
    bytes: f64,
    window: Option<usize>,
}

struct Profile {
    blocks: Vec<Block>,
    tail: TailMetrics,
}

fn build_profile(
    stats: &PositionalStats,
    total_decls: u64,
    tail: &TailProfile,
) -> Result<Profile, IndexError> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut remaining = total_decls;
    let mut last_window: Option<(usize, &WindowStats)> = None;
    for (i, w) in stats.windows.iter().enumerate() {
        if w.decls > 0 {
            last_window = Some((i, w));
        }
    }
    for (i, w) in stats.windows.iter().enumerate() {
        if w.decls == 0 || remaining == 0 {
            continue;
        }
        let take = w.decls.min(remaining);
        let frac = take as f64 / w.decls as f64;
        blocks.push(Block {
            decls: take,
            exprs: w.expr_records as f64 * frac,
            lines: w.lines as f64 * frac,
            bytes: w.bytes as f64 * frac,
            window: Some(i),
        });
        remaining -= take;
    }
    let indexed_decls = total_decls - remaining;
    let mut tail_metrics = TailMetrics {
        tail_decls: 0,
        tail_exprs_per_decl: 0.0,
        tail_lines_per_decl: 0.0,
        tail_bytes_per_decl: 0.0,
        indexed_decls,
    };
    if remaining > 0 {
        let (_, lw) = last_window.ok_or_else(|| {
            IndexError::BadIndex(
                "cannot extrapolate capacity: no window contains declarations".into(),
            )
        })?;
        let r = remaining as f64;
        let last_epd = lw.expr_records as f64 / lw.decls as f64;
        let last_lpd = lw.lines as f64 / lw.decls as f64;
        let last_bpd = lw.bytes as f64 / lw.decls as f64;
        let (t_lpd, t_bpd, t_epd) = match &tail.anchor {
            Some(a) => {
                if !a.expr_per_line_ratio.is_finite() || a.expr_per_line_ratio < 0.0 {
                    return Err(IndexError::BadIndex(
                        "anchored expr_per_line_ratio must be a finite non-negative number".into(),
                    ));
                }
                if a.total_lines < stats.lines {
                    return Err(IndexError::BadIndex(format!(
                        "anchored total_lines {} is less than the indexed {} lines",
                        a.total_lines, stats.lines
                    )));
                }
                if a.total_bytes < stats.bytes {
                    return Err(IndexError::BadIndex(format!(
                        "anchored total_bytes {} is less than the indexed {} bytes",
                        a.total_bytes, stats.bytes
                    )));
                }
                let lpd = (a.total_lines as f64 - stats.lines as f64) / r;
                let bpd = (a.total_bytes as f64 - stats.bytes as f64) / r;
                let epd = lpd * a.expr_per_line_ratio;
                (lpd, bpd, epd)
            }
            None => (last_lpd, last_bpd, last_epd),
        };
        let t_lpd = t_lpd * tail.line_per_decl_scale;
        let t_bpd = t_bpd * tail.byte_per_decl_scale;
        let t_epd = t_epd * tail.expr_per_decl_scale;
        tail_metrics = TailMetrics {
            tail_decls: remaining,
            tail_exprs_per_decl: t_epd,
            tail_lines_per_decl: t_lpd,
            tail_bytes_per_decl: t_bpd,
            indexed_decls,
        };
        blocks.push(Block {
            decls: remaining,
            exprs: t_epd * r,
            lines: t_lpd * r,
            bytes: t_bpd * r,
            window: None,
        });
    }
    Ok(Profile {
        blocks,
        tail: tail_metrics,
    })
}

/// Cumulative projected (exprs, lines, bytes) for the first `decls` declarations.
pub fn cumulative_at_decls(
    stats: &PositionalStats,
    total_decls: u64,
    tail: &TailProfile,
    decls: f64,
) -> Result<(f64, f64, f64), IndexError> {
    let p = build_profile(stats, total_decls, tail)?;
    Ok(profile_cumulative(&p.blocks, decls))
}

fn profile_cumulative(blocks: &[Block], decls: f64) -> (f64, f64, f64) {
    let mut left = decls.max(0.0);
    let mut e = 0.0;
    let mut l = 0.0;
    let mut b = 0.0;
    for blk in blocks {
        if left <= 0.0 {
            break;
        }
        let bd = blk.decls as f64;
        if left >= bd {
            e += blk.exprs;
            l += blk.lines;
            b += blk.bytes;
            left -= bd;
        } else {
            let frac = left / bd;
            e += blk.exprs * frac;
            l += blk.lines * frac;
            b += blk.bytes * frac;
            left = 0.0;
        }
    }
    (e, l, b)
}

/// Find the declaration position (fractional) at which cumulative projected
/// lines reach `target_lines`.
pub fn decls_for_lines(
    stats: &PositionalStats,
    total_decls: u64,
    tail: &TailProfile,
    target_lines: f64,
) -> Result<f64, IndexError> {
    let p = build_profile(stats, total_decls, tail)?;
    let mut cum_lines = 0.0;
    let mut cum_decls = 0.0;
    for blk in &p.blocks {
        if blk.lines <= 0.0 {
            cum_decls += blk.decls as f64;
            continue;
        }
        if cum_lines + blk.lines >= target_lines {
            let frac = ((target_lines - cum_lines) / blk.lines).clamp(0.0, 1.0);
            return Ok(cum_decls + frac * blk.decls as f64);
        }
        cum_lines += blk.lines;
        cum_decls += blk.decls as f64;
    }
    Ok(total_decls as f64)
}

/// Arena capacity (expression-constructor slots) needed to cover `cover_decls`.
pub fn calibrate_arena_cap(
    stats: &PositionalStats,
    total_decls: u64,
    cover_decls: u64,
    tail: &TailProfile,
) -> Result<u64, IndexError> {
    let d = cover_decls.min(total_decls) as f64;
    let (e, _, _) = cumulative_at_decls(stats, total_decls, tail, d)?;
    Ok(e.ceil().max(0.0) as u64)
}

/// Arena capacity calibrated from a fractional declaration position.
pub fn calibrate_arena_cap_f64(
    stats: &PositionalStats,
    total_decls: u64,
    cover_decls: f64,
    tail: &TailProfile,
) -> Result<u64, IndexError> {
    let d = cover_decls.clamp(0.0, total_decls as f64);
    let (e, _, _) = cumulative_at_decls(stats, total_decls, tail, d)?;
    Ok(e.ceil().max(0.0) as u64)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CapacityModel {
    /// Fixed arena capacity in expression-constructor slots.
    pub arena_cap_exprs: u64,
    /// Working bytes per arena slot, only for reporting an arena RAM figure.
    pub bytes_per_expr: u64,
    /// Full number of declarations to project over (may exceed the indexed count).
    pub total_decls: u64,
    pub tail: TailProfile,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CapacityEstimate {
    pub arena_cap_exprs: u64,
    pub arena_bytes: u64,
    pub bytes_per_expr: u64,
    pub total_decls: u64,
    pub covered_decls: u64,
    pub covered_fraction: f64,
    pub covered_lines: u64,
    pub covered_bytes: u64,
    pub total_required_exprs: u64,
    pub total_required_lines: u64,
    pub total_required_bytes: u64,
    pub excess_exprs: u64,
    pub feasible: bool,
    pub boundary_window: Option<usize>,
    pub boundary_in_tail: bool,
    pub tail: TailMetrics,
}

/// Predict coverage for a fixed arena capacity.
pub fn predict(
    stats: &PositionalStats,
    model: &CapacityModel,
) -> Result<CapacityEstimate, IndexError> {
    let p = build_profile(stats, model.total_decls, &model.tail)?;
    let cap = model.arena_cap_exprs as f64;
    let mut cum_e = 0.0;
    let mut cum_l = 0.0;
    let mut cum_b = 0.0;
    let mut covered: u64 = 0;
    let mut boundary_window = None;
    let mut boundary_in_tail = false;
    let mut total_e = 0.0;
    let mut total_l = 0.0;
    let mut total_b = 0.0;
    for blk in &p.blocks {
        total_e += blk.exprs;
        total_l += blk.lines;
        total_b += blk.bytes;
    }
    for blk in &p.blocks {
        let bd = blk.decls as f64;
        let rate = blk.exprs / bd;
        let all_fit = rate <= 0.0 || cum_e + blk.exprs <= cap + 1e-9;
        if all_fit {
            cum_e += blk.exprs;
            cum_l += blk.lines;
            cum_b += blk.bytes;
            covered += blk.decls;
        } else {
            let avail = (cap - cum_e).max(0.0);
            let k = (avail / rate + 1e-9).floor().clamp(0.0, bd);
            let frac = k / bd;
            cum_l += blk.lines * frac;
            cum_b += blk.bytes * frac;
            covered += k as u64;
            boundary_window = blk.window;
            boundary_in_tail = blk.window.is_none();
            break;
        }
    }
    let total_required_exprs = total_e.ceil().max(0.0) as u64;
    let excess_exprs = (total_e - cap).max(0.0).ceil() as u64;
    let feasible = covered == model.total_decls;
    let fraction = if model.total_decls == 0 {
        1.0
    } else {
        covered as f64 / model.total_decls as f64
    };
    Ok(CapacityEstimate {
        arena_cap_exprs: model.arena_cap_exprs,
        arena_bytes: model.arena_cap_exprs.saturating_mul(model.bytes_per_expr),
        bytes_per_expr: model.bytes_per_expr,
        total_decls: model.total_decls,
        covered_decls: covered,
        covered_fraction: fraction,
        covered_lines: cum_l.round() as u64,
        covered_bytes: cum_b.round() as u64,
        total_required_exprs,
        total_required_lines: total_l.round() as u64,
        total_required_bytes: total_b.round() as u64,
        excess_exprs,
        feasible,
        boundary_window,
        boundary_in_tail,
        tail: p.tail,
    })
}

/// Predict using an opened index and its full declaration count.
pub fn predict_index(index: &Index, model: &CapacityModel) -> Result<CapacityEstimate, IndexError> {
    let stats = index.stats()?;
    predict(&stats, model)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConRonCalibration {
    pub total_decls: u64,
    pub accepted_decls: u64,
    pub accepted_fraction: f64,
    pub arena_cap_for_accepted: u64,
    pub estimate: CapacityEstimate,
    pub accepted_lines_reported: u64,
    pub declined_lines_reported: u64,
    pub decls_at_declined_lines: f64,
    pub arena_cap_low: u64,
    pub arena_cap_high: u64,
    pub arena_bytes_low: u64,
    pub arena_bytes_high: u64,
    pub tail: TailMetrics,
}

/// Reproduce con-ron's 69.0% accepted boundary as a predictable limit:
/// calibrate the arena cap to cover the reported 1,598,150 declarations, then
/// verify the forward prediction with that cap, and report the bracket implied
/// by the two tested prefixes (1,071,000,000 accepted lines; 1,285,000,000
/// declined lines).
pub fn calibrate_con_ron(
    stats: &PositionalStats,
    total_decls: u64,
    accepted_decls: u64,
    accepted_lines: u64,
    declined_lines: u64,
    bytes_per_expr: u64,
    tail: &TailProfile,
) -> Result<ConRonCalibration, IndexError> {
    if total_decls == 0 {
        return Err(IndexError::BadIndex(
            "total_decls must be greater than zero for con-ron calibration".into(),
        ));
    }
    if accepted_decls > total_decls {
        return Err(IndexError::BadIndex(format!(
            "accepted_decls {accepted_decls} exceeds total_decls {total_decls}"
        )));
    }
    let cap = calibrate_arena_cap(stats, total_decls, accepted_decls, tail)?;
    let model = CapacityModel {
        arena_cap_exprs: cap,
        bytes_per_expr,
        total_decls,
        tail: *tail,
    };
    let estimate = predict(stats, &model)?;
    let declined_decls = decls_for_lines(stats, total_decls, tail, declined_lines as f64)?;
    let cap_high = calibrate_arena_cap_f64(stats, total_decls, declined_decls, tail)?;
    let _ = accepted_lines;
    let p = build_profile(stats, total_decls, tail)?;
    Ok(ConRonCalibration {
        total_decls,
        accepted_decls,
        accepted_fraction: accepted_decls as f64 / total_decls as f64,
        arena_cap_for_accepted: cap,
        estimate,
        accepted_lines_reported: accepted_lines,
        declined_lines_reported: declined_lines,
        decls_at_declined_lines: declined_decls,
        arena_cap_low: cap,
        arena_cap_high: cap_high,
        arena_bytes_low: cap.saturating_mul(bytes_per_expr),
        arena_bytes_high: cap_high.saturating_mul(bytes_per_expr),
        tail: p.tail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{KindCounts, WindowStats};

    fn stats_with_windows() -> PositionalStats {
        // Two windows with different positional rates.
        let w0 = WindowStats {
            index: 0,
            start_line: 1,
            start_byte: 0,
            bytes: 1_000_000,
            lines: 100_000,
            decls: 2_000,
            expr_records: 120_000,
            name_records: 10_000,
            level_records: 100,
            kinds: KindCounts::default(),
        };
        let w1 = WindowStats {
            index: 1,
            start_line: 100_001,
            start_byte: 1_000_000,
            bytes: 1_000_000,
            lines: 200_000,
            decls: 1_000,
            expr_records: 180_000,
            name_records: 20_000,
            level_records: 100,
            kinds: KindCounts::default(),
        };
        PositionalStats {
            bytes: 2_000_000,
            lines: 300_000,
            decls: 3_000,
            kinds: KindCounts::default(),
            name_records: 30_000,
            level_records: 200,
            expr_records: 300_000,
            meta_records: 1,
            windows: vec![w0, w1],
        }
    }

    #[test]
    fn positional_model_uses_windows_not_global_ratio() {
        let s = stats_with_windows();
        // Total decls equal indexed decls: no tail extrapolation.
        // Window 0: 60 expr/decl; window 1: 180 expr/decl.
        // Cap 120,000 + 50 * 180 = 189,000 covers 2,000 + 50 = 2,050... no:
        // a cap of 189,000 covers all of window 0 (120,000) plus 69,000/180
        // = 383 decls of window 1, i.e. 2,383 decls. Use 120,000 + 900*180
        // = 282,000 to cover 2,900? For a clean boundary use cap = 249,000:
        // 120,000 + 129,000 -> 716 decls, not round. Pick cap = 120,000 +
        // 500*180 = 210,000 -> 2,500 decls.
        let model = CapacityModel {
            arena_cap_exprs: 120_000 + 500 * 180,
            bytes_per_expr: 32,
            total_decls: 3_000,
            tail: TailProfile::last_window(),
        };
        let est = predict(&s, &model).unwrap();
        assert_eq!(est.covered_decls, 2_500);
        assert!(!est.feasible);
        assert_eq!(est.boundary_window, Some(1));
        assert!(!est.boundary_in_tail);
        assert!((est.covered_fraction - 2_500.0 / 3_000.0).abs() < 1e-12);
        // A single global-average model (300,000 / 3,000 = 100 expr/decl)
        // would cover only 2,100 declarations at the same cap.
        let global_covered = model.arena_cap_exprs / 100;
        assert_eq!(global_covered, 2_100);
        assert_ne!(global_covered, est.covered_decls);
    }

    #[test]
    fn calibration_roundtrips() {
        let s = stats_with_windows();
        let tail = TailProfile::last_window();
        let cap = calibrate_arena_cap(&s, 10_000, 6_000, &tail).unwrap();
        let model = CapacityModel {
            arena_cap_exprs: cap,
            bytes_per_expr: 48,
            total_decls: 10_000,
            tail,
        };
        let est = predict(&s, &model).unwrap();
        assert_eq!(est.covered_decls, 6_000);
        assert!(!est.feasible);
        // Tail rates equal last window rates.
        let last_epd = 180_000.0 / 1_000.0;
        assert!((est.tail.tail_exprs_per_decl - last_epd).abs() < 1e-9);
    }

    #[test]
    fn anchored_tail_hits_total_lines() {
        let s = stats_with_windows();
        let tail = TailProfile::anchored(1_300_000, 9_000_000, 1.0);
        let (_, lines, bytes) = cumulative_at_decls(&s, 3_000 + 1_000, &tail, 4_000.0).unwrap();
        assert!((lines - 1_300_000.0).abs() < 1.0);
        assert!((bytes - 9_000_000.0).abs() < 1.0);
    }
}
