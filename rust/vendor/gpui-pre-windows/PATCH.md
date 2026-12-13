# Apex patch to gpui-pre-windows 0.3.10

This folder is the crates.io release of gpui-pre-windows 0.3.10 (GPUI's Windows platform) with two changes, wired in by
`[patch.crates-io]` in `rust/Cargo.toml`.

- **An app-wide zoom (issue #1, Apex's Text size).** `gpui_windows::zoom::{set, get, apply}` keep a multiplier on
  Windows' display scale. Every place the platform turns a DPI into GPUI's scale factor goes through
  `zoom::scale_for_dpi`: a new window (`window.rs`), `WM_DPICHANGED` (`events.rs`) and a display's bounds
  (`display.rs`). Text, controls, hit testing and window sizes all scale together, as at a higher DPI, and stay crisp.
  `zoom::apply(hwnd)` posts `WM_GPUI_ZOOM_CHANGED`. The window takes the new scale and lays out again at its size on
  screen.

- **The DirectX devices are made beside the text system (launch time).** `WindowsPlatform::new` made the
  DirectWrite text system (80 to 150 ms) and `run` then made the DirectX devices (150 ms or more), one after the
  other, before any of the app's code ran. `new` now starts the devices on a thread of their own
  (`gpui-directx-devices`) and `attach_gpu` takes them (or makes them itself when that thread didn't). A platform
  that turns out headless just drops them.

GPUI's own `Window::set_scale_factor` exists only in test builds. Titanium sizes everything in fixed pixels, so a
zoom in the platform was the one place that scales it all. Remove the folder and the patch when GPUI offers a zoom.
`Cargo.toml.orig` and `Cargo.lock` were dropped.
