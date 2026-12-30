//! Linux /proc/self/status peak-RSS probe (best effort; None elsewhere).

use std::fs;

fn status_kb(key: &str) -> Option<u64> {
    let text = fs::read_to_string("/proc/self/status").ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(key) {
            let rest = rest.trim_start_matches(':');
            let num = rest.split_whitespace().next()?;
            return num.parse::<u64>().ok();
        }
    }
    None
}

/// Peak resident set size (VmHWM) in bytes, if the platform exposes it.
pub fn peak_rss_bytes() -> Option<u64> {
    status_kb("VmHWM").map(|kb| kb * 1024)
}

/// Current resident set size (VmRSS) in bytes, if available.
pub fn current_rss_bytes() -> Option<u64> {
    status_kb("VmRSS").map(|kb| kb * 1024)
}
