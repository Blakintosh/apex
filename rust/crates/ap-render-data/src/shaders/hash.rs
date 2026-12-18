//! The names the shader module uses for the cache hashes. The recipes live in `hashing` (MD4, [`CacheHash`], the define
//! key, file signatures); this file re-exports them and adapts the two shapes the shader callers use: a define list
//! of [`ShaderDefine`]s, and the one-argument seeded hash.

use super::define::ShaderDefine;

pub use crate::hashing::{CacheHash, Md4};

/// APE `Gfx_Md4Seeded` with the seed 0 every shader hash uses: `MD4(u32le(0) || data)`.
pub fn seeded(data: &[u8]) -> CacheHash {
    Md4::seeded(data, 0)
}

/// APE `Gfx_Md4Chain`: `MD4(previous digest || data)`.
pub fn chain(previous: CacheHash, data: &[u8]) -> CacheHash {
    Md4::chain(previous, data)
}

/// The shader `_deps` key over an ordered define list ([`crate::hashing::define_key`]).
pub fn define_key(defines: &[ShaderDefine]) -> CacheHash {
    crate::hashing::define_key(defines.iter().map(|d| (d.name.as_str(), d.value.as_str())))
}
