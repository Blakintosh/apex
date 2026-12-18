//! The preview's CPU-side asset data (C# `Apex.Render.Data.Assets`): the xmesh and xanim caches parsed into meshes and
//! clips, the GPU-shaped vertex and index data the renderer uploads later (no GPU here), the image cache index, the
//! engine's built-in images, the LOD slots of an xmodel, the stock cache and the lookup that finds a model's cache
//! files.
//!
//! What needs the cache pipeline (LZ4 containers, cache keys, the converters) takes it as an argument, so the parsers and
//! the lookups are tested without it: `PayloadReader` reads a cache file's payload (`Lz4Files` is the real one),
//! `FileSigner` names a source file's hash (`hashing::Signatures` is the real one), `LocatorBackend` computes the cache
//! keys and converts what's missing (`ToolsGfxBackend` is the real one).

pub mod backend;
pub mod builtin_images;
pub mod dxgi;
pub mod gdt;
pub mod gpu_mesh;
pub mod image_cache;
pub mod lod_slots;
pub mod math;
pub mod model_locator;
pub mod stock;
pub mod xanim;
pub mod xmesh;

use std::path::Path;

pub use crate::conversion::{IMAGE_CACHE_VERSION, XANIM_CACHE_VERSION, XBIN_CACHE_VERSION, XMESH_CACHE_VERSION};

pub use backend::ToolsGfxBackend;
pub use builtin_images::BuiltinImages;
pub use crate::io::{DataError, DataResult as Result};
pub use gpu_mesh::{BoneBuffer, GenericVertex, GenericVertexLayout, GpuMesh, GpuSurface};
pub use image_cache::{CachedImage, ImageCache, ImageCacheEntry, ImageClass, ImageLevel, ImageSettings};
pub use lod_slots::{XModelLodSlot, XModelLodSlots};
pub use model_locator::{
    CacheDirs, CacheLocation, CacheMatch, CacheOrigin, CachePolicy, ConvertJob, Converted, KeyedFile, LocatorBackend, ModelCacheLocator,
    XAnimQuery,
};
pub use stock::{StockCache, StockManifestLookup};
pub use xanim::{XAnimBone, XAnimData, XAnimNote, XBinCache};
pub use xmesh::{XMeshBaseMat, XMeshBone, XMeshBoneBounds, XMeshData, XMeshSurface, XMeshTriangle, XMeshVertex};

/// Reads a ToolsGfx cache file and hands back its decompressed payload (C# `Lz4Container.ReadFile`). `Lz4Files` is the
/// real one; a closure `Fn(&Path) -> Result<Vec<u8>>` is one too (for a test, or a payload already in memory).
pub trait PayloadReader {
    fn read_payload(&self, path: &Path) -> Result<Vec<u8>>;
}

impl<F> PayloadReader for F
where
    F: Fn(&Path) -> Result<Vec<u8>>,
{
    fn read_payload(&self, path: &Path) -> Result<Vec<u8>> {
        self(path)
    }
}

/// `*.lz4` files read from disk: `u32 size` + one raw LZ4 block ([`crate::io::lz4_read_file`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct Lz4Files;

impl PayloadReader for Lz4Files {
    fn read_payload(&self, path: &Path) -> Result<Vec<u8>> {
        crate::io::lz4_read_file(path)
    }
}
