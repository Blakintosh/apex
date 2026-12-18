# Apex patch to gpui_renderer_d3d11 0.3.0

This folder is the crates.io release of `gpui_renderer_d3d11 0.3.0` (official GPUI's Windows D3D11 renderer) with one
change, wired in by `[patch.crates-io]` in `rust/Cargo.toml`.

- **Topmost DirectComposition target (`src/directx_renderer.rs`).** `DirectComposition::new` calls
  `CreateTargetForHwnd(hwnd, true)` instead of `false`. GPUI 0.3.0 switched from `true` to `false`, which occupies the
  HWND's sole non-topmost DirectComposition target and causes `titanium-kit`'s `viewport` crate
  (`CreateTargetForHwnd(hwnd, false)`) to fail, leaving GPUI's transparent viewport holes showing straight through to
  the desktop behind Apex. Restoring `true` lets `viewport` attach its backstop and 3D swap chains underneath GPUI's UI
  layer again.

`Cargo.toml.orig`, `Cargo.lock`, `.cargo-ok`, and `.cargo_vcs_info.json` were dropped.
