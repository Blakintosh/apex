//! Converting BO3 source exports into the cache files APE would have written (C# `Apex.Render.Data.Conversion`).
//!
//! Apex reads APE's own cache first and converts only what's missing, into its own cache ([`ApexToolsGfxCache`]).
//! The converted bytes must equal APE's, so every step reproduces APE's arithmetic: MSVC's `std::sort`
//! ([`msvc_sort`]), msvcr110's transcendentals ([`crt_math`]), and float expressions grouped exactly as the exe
//! evaluates them.
//!
//! How the renderer asks for a converted file:
//!
//! 1. Work out the cache path: [`xmodel::xmesh_cache_relative_path`], [`xmodel::xbin_cache_relative_path`],
//!    [`xanim::cache_relative_path`], [`images::cache_relative_path`] (each under its version folder, the same in
//!    APE's `share\assetconvert\ToolsGfx` and in Apex's cache).
//! 2. Look in APE's cache, then [`ApexToolsGfxCache::get_or_convert`] with the matching converter:
//!    [`xmodel::convert_xmesh`], [`xmodel::convert_xbin`], [`xanim::convert_files`], [`images::convert_face`]. The
//!    [`CachePolicy`] says which of those steps may run.

mod bin_tokens;
mod cache;
pub mod crt_math;
mod crt_tables;
pub mod images;
pub mod msvc_sort;
pub mod xanim;
pub mod xmodel;

pub use cache::{
    ApexToolsGfxCache, CacheOrigin, CachePolicy, ConversionEvent, ConversionLog, IMAGE_CACHE_VERSION, Resolved,
    SHADER_CACHE_FLAGS, SHADER_CACHE_VERSION, XANIM_CACHE_VERSION, XBIN_CACHE_VERSION, XMESH_CACHE_VERSION,
};
