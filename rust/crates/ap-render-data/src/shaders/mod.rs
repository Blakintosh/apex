//! Shaders (C# `Apex.Render.Data.Shaders`): the ToolsGfx shader cache APE built under the Mod Tools install, the
//! compile fallback for custom sources (the compiler itself is the renderer's, behind [`ShaderCompiler`]), and DXBC
//! reflection parsed in-house.
//!
//! How a stage gets its bytecode: a [`ShaderVariantKey`] (source, stage, ordered defines, entry, profile) hashes to a
//! define key that names a `_deps` file; the deps file names the blob by its code hash; the blob is the DXBC.
//! [`ShaderCache::load`] does that lookup in APE's cache, then Apex's, then compiles.

mod cache;
mod compile;
mod define;
mod deps;
mod dxbc;
mod hash;
mod paths;
mod reads;

pub use cache::{ShaderBinary, ShaderCache, ShaderCachePaths, ShaderCachePolicy, ShaderOrigin, read_cached_entry};
pub use compile::{
    COMPILE_FLAGS, CompileFailure, CompileInput, CompileOutput, CompiledVariant, IncludedFile, ShaderCompiler,
    ShaderIncludes, code_hash, compile_macros, compile_source, find_source, has_all_sources, is_current, resign,
};
pub use define::{ShaderDefine, ShaderStage};
pub use deps::{ShaderDependency, ShaderDepsFile, ShaderVariantKey, extract_dxbc};
pub use dxbc::{
    DxbcError, DxbcReflection, ShaderConstantBuffer, ShaderInputType, ShaderResourceBinding, ShaderResourceDimension,
    ShaderSignatureElement, ShaderVariable, ShaderVariableType,
};
pub use hash::{CacheHash, Md4, chain, define_key, seeded};
pub use reads::reads_constant;

// Shared with techsets: .NET's path rules.
pub(crate) use paths::{full_path as full_path_of, relative as relative_path};

use std::path::{Path, PathBuf};

/// Why a variant couldn't be loaded. The message is what the preview shows (C# `TryLoad`'s error).
#[derive(Debug, thiserror::Error)]
pub enum ShaderError {
    /// Not cached, and there is no source to compile it from (or compiling is off, or there's no compiler).
    #[error("{message}")]
    Miss { key: Box<ShaderVariantKey>, message: String },
    /// The source failed to compile. `files` are the source and the includes it opened before failing (full
    /// paths): editing one may fix it.
    #[error("{message}")]
    Compile { key: Box<ShaderVariantKey>, message: String, files: Vec<PathBuf> },
    /// A damaged cache file.
    #[error("{0}")]
    InvalidData(String),
    /// A file couldn't be read or written.
    #[error("{path}: {message}")]
    Io { path: PathBuf, message: String },
    /// The bytecode's reflection is malformed.
    #[error("{0}")]
    Reflection(#[from] DxbcError),
}

impl ShaderError {
    pub(crate) fn io(path: &Path, e: &std::io::Error) -> Self {
        ShaderError::Io { path: path.to_path_buf(), message: e.to_string() }
    }

    /// A cache write that failed, named by the file the cache was writing (the write's own path is its temp file).
    pub(crate) fn write(path: &Path, e: crate::io::DataError) -> Self {
        match e {
            crate::io::DataError::Io { source, .. } => ShaderError::io(path, &source),
            other => ShaderError::InvalidData(other.to_string()),
        }
    }
}
