//! `APEX_PREVIEW_STATS_LOG=<file>` (AP-PREV-46): the preview's status line in full, appended to a file each time a new
//! GPU time lands, for scripted performance checks. Inert unless set.

use std::io::Write as _;
use std::path::PathBuf;

/// The log file, when the variable is set.
pub fn path() -> Option<PathBuf> {
    std::env::var_os("APEX_PREVIEW_STATS_LOG").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Appends `line` (best effort: a locked file loses the line).
pub fn append(line: &str) {
    let Some(p) = path() else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{line}");
    }
}

/// "ToolsGfx · <adapter> · <state> · LOD<n> <tris> tris · W×H · cpu x.x ms · gpu x.x ms · N warnings" (gpu left out
/// while it is NaN).
pub fn line(stats: &crate::renderer::PreviewStats, state: &str, warnings: usize) -> String {
    let mut t = format!("ToolsGfx · {} · {state}", stats.adapter);
    if stats.width > 0 {
        t.push_str(&format!(" · LOD{} {} tris · {}×{} · cpu {:.1} ms", stats.lod, stats.triangles, stats.width, stats.height, stats.cpu_ms));
        if !stats.gpu_ms.is_nan() {
            t.push_str(&format!(" · gpu {:.1} ms", stats.gpu_ms));
        }
    }
    if warnings > 0 {
        t.push_str(&format!(" · {warnings} warning{}", if warnings == 1 { "" } else { "s" }));
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prev_46_the_full_status_line() {
        let mut s = crate::renderer::PreviewStats { adapter: "GPU".into(), gpu_ms: f64::NAN, ..Default::default() };
        assert_eq!(line(&s, "Morning", 0), "ToolsGfx · GPU · Morning");
        s.width = 640;
        s.height = 360;
        s.triangles = 1840;
        s.cpu_ms = 1.25;
        s.gpu_ms = 0.61;
        assert_eq!(line(&s, "Day", 2), "ToolsGfx · GPU · Day · LOD0 1840 tris · 640×360 · cpu 1.2 ms · gpu 0.6 ms · 2 warnings");
    }
}
