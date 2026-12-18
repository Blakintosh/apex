//! The 3D preview's D3D11 renderer (C# `Apex.Render`): APE's ToolsGfx preview frame drawn with APE's own shaders from
//! the user's install, bit-faithful to the C# where it is, hosted by titanium-kit's `viewport` crate.
//!
//! The pieces, bottom up:
//!
//! - [`gpu`], [`states`], [`shaders`], [`constants`]: D3D11 objects, ToolsGfx state words, shader programs bound by
//!   reflected name, and the engine's constant buffers byte for byte.
//! - [`scene`]: APE's camera and view maths, sun-shadow cascades and cb9.
//! - [`targets`] and [`passes`]: APE's render-target table and every pass of `ToolsGfx_PreviewRenderFrame`.
//! - [`data`], [`assets`], [`environment`]: the install's data (GDTs, techsets, shaders, images, models) prepared on the
//!   CPU and made into GPU models; the lighting states and skyboxes.
//! - [`renderer`]: [`renderer::PreviewRenderer`], a `viewport::Renderer` drawing one prepared model, and
//!   [`camera`]: the orbit and first-person cameras the preview pane drives it with.
//! - [`preview`]: what the editor's preview pane prepares with it: the GDT overlay of unsaved edits, the prepared-model
//!   reuse, the composed viewmodel of an anim and its playback clock.

// allow: the D3D11 boundary of the renderer. Every call into the `windows` crate is `unsafe`; each block carries a
// `// SAFETY:` comment, and nothing unsafe leaks through the public API.
#![allow(unsafe_code)]
#![cfg(windows)]

pub mod constants;
pub mod gpu;
pub mod shaders;
pub mod states;
pub mod scene;
pub mod passes;
pub mod targets;
pub mod data;
pub mod assets;
pub mod bake;
pub mod camera;
pub mod device;
pub mod ispc;
pub mod environment;
pub mod renderer;
pub mod timer;
pub mod shooter;
pub mod preview;
