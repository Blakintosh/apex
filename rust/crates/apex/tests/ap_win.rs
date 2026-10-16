//! What the built exe carries for Windows (AP-WIN-11, AP-WIN-15): read from `Apex.exe` itself, as Explorer and the
//! loader see it.
#![allow(clippy::disallowed_methods, reason = "a test reading the built exe and the icon it embeds")]
#![allow(clippy::expect_used, reason = "a missing file should stop the test with its reason")]

use std::path::PathBuf;

fn exe() -> Vec<u8> {
    std::fs::read(env!("CARGO_BIN_EXE_Apex")).expect("the built Apex.exe")
}

fn find(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// Display scaling stays sharp: the exe's manifest declares per-monitor (v2) DPI awareness, so Windows hands GPUI the
/// real scale rather than stretching a 96-DPI bitmap.
#[test]
fn ap_win_15_the_exe_declares_per_monitor_dpi_awareness() {
    let exe = exe();
    assert!(find(&exe, b"PerMonitorV2"), "no PerMonitorV2 dpiAwareness in the manifest");
    assert!(find(&exe, b"true/pm"), "no per-monitor dpiAware fallback in the manifest");
}

/// The exe embeds 0.4.4's `apex.ico` (icon resource 1, which GPUI also loads for the taskbar and Alt+Tab): the first
/// image's bytes are in it.
#[test]
fn ap_win_11_the_exe_carries_the_apex_icon() {
    let ico = std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../Apex.Editor/Assets/apex.ico")).expect("apex.ico");
    let u32_at = |i: usize| u32::from_le_bytes([ico[i], ico[i + 1], ico[i + 2], ico[i + 3]]) as usize;
    // ICONDIR (6 bytes), then the first ICONDIRENTRY: its image's size at +8 and offset at +12.
    let (size, offset) = (u32_at(6 + 8), u32_at(6 + 12));
    let image = &ico[offset..offset + size.min(512)];
    assert!(find(&exe(), image), "the icon's first image isn't in the exe");
}
