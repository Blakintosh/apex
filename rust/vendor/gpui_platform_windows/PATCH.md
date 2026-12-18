# Apex patch to gpui_platform_windows 0.3.0

This folder is the crates.io release of gpui_platform_windows 0.3.0 (official GPUI's Windows platform) with one change,
wired in by `[patch.crates-io]` in `rust/Cargo.toml`.

- **An app-wide zoom (issue #1, Apex's Text size).** `gpui_platform_windows::zoom::{set, get, apply}` keep a multiplier
  on Windows' display scale. Every place the platform turns a DPI into GPUI's scale factor goes through
  `zoom::scale_for_dpi`: a new window (`window.rs`), `WM_DPICHANGED` (`events.rs`) and a display's bounds
  (`display.rs`). Text, controls, hit testing and window sizes all scale together, as at a higher DPI, and stay crisp.
  `zoom::apply(hwnd)` posts `WM_GPUI_ZOOM_CHANGED`. The window takes the new scale and lays out again at its size on
  screen.

The gpui-pre-windows 0.3.10 patch also made the DirectX devices on a thread beside the text system, to save launch
time. GPUI 0.3.0 replaced that start-up path (`attach_gpu` now makes a `GraphicsSession`), so that half was not carried
over; port it again if launch time regresses.

GPUI's own `Window::set_scale_factor` exists only in test builds. Titanium sizes everything in fixed pixels, so a
zoom in the platform was the one place that scales it all. Remove the folder and the patch when GPUI offers a zoom.
`Cargo.toml.orig` and `Cargo.lock` were dropped.
