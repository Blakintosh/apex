//! The 3D preview's data, without a GPU (C# `Apex.Render.Data`): reading APE's ToolsGfx caches and converting what's
//! missing bit-exact with APE, the shader cache and techsets that bind materials, models, animation and lighting.
//! `ap-render` turns these into D3D11 resources.

// The cache pipeline: byte readers and LZ4, cache keys and hashes, and the converters (xmodel, xanim, images).
pub mod conversion;
pub mod hashing;
pub mod io;

// Shaders and how materials bind them.
pub mod shaders;
pub mod techsets;

// Scene data.
pub mod animation;
pub mod assets;
pub mod lighting;
