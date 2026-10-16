//! How APE names its cache files (C# `Apex.Render.Data.Hashing`): MD4 digests chained over the source files and the
//! settings that shaped a conversion (AP-DATA-46..52).
//!
//! - [`Md4`] is RFC 1320 MD4; APE's two entry points are [`Md4::seeded`] and [`Md4::chain`].
//! - [`CacheHash`] is a digest, printed in file names as four little-endian words (`%08x` x4), so each 4-byte group
//!   reads byte-reversed against the usual MD4 hex.
//! - [`keys`] holds the recipes: a file's signature, the shader define key, the xmesh and xanim keys.
//! - [`Signatures`] memoises file signatures by (path, write time, size), across sessions for big files.

mod keys;
mod md4;
mod signatures;

pub use keys::{AutoLodAlgo, XModelLodParameters, define_key, xanim_hash, xmesh_hash};
pub(crate) use keys::{parse_invariant_f32, parse_invariant_f64};
pub use md4::Md4;
pub use signatures::{PERSIST_MIN_BYTES, Signatures, file_signature_uncached};

use std::fmt;

/// A 128-bit ToolsGfx cache hash: an MD4 digest, kept in digest byte order (C# `CacheHash`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CacheHash(pub [u8; 16]);

impl CacheHash {
    /// The all-zero hash: the define key of an empty define list.
    pub const ZERO: CacheHash = CacheHash([0; 16]);

    /// A hash from its 16 digest bytes.
    pub const fn from_digest(digest: [u8; 16]) -> Self {
        CacheHash(digest)
    }

    /// The 16 digest bytes.
    pub const fn digest(&self) -> [u8; 16] {
        self.0
    }

    /// Little-endian word `i` (0..4) of the digest.
    pub fn word(&self, i: usize) -> u32 {
        let b = &self.0[4 * i..4 * i + 4];
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }

    /// The first little-endian word: APE's define-key loop restarts the chain when it is 0.
    pub fn word0(&self) -> u32 {
        self.word(0)
    }

    pub fn is_zero(&self) -> bool {
        self.0 == [0; 16]
    }

    /// The 32-digit lower-case form cache file names use: `%08x` over each little-endian word.
    pub fn to_file_name(&self) -> String {
        format!("{:08x}{:08x}{:08x}{:08x}", self.word(0), self.word(1), self.word(2), self.word(3))
    }

    /// Plain digest hex in byte order, as `filesignature.db` and `_deps` files store it.
    pub fn to_digest_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Parses the file-name form ([`CacheHash::to_file_name`]): exactly 32 hex digits, either case.
    pub fn parse_file_name(text: &str) -> Option<CacheHash> {
        if text.len() != 32 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut d = [0u8; 16];
        for i in 0..4 {
            let w = u32::from_str_radix(&text[8 * i..8 * i + 8], 16).ok()?;
            d[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
        }
        Some(CacheHash(d))
    }
}

impl fmt::Display for CacheHash {
    /// The file-name form.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_file_name())
    }
}

impl fmt::Debug for CacheHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CacheHash({})", self.to_file_name())
    }
}

/// C#'s `Encoding.ASCII.GetBytes`: each UTF-16 unit above 0x7F becomes `?` (so a character outside the BMP is `??`).
pub(crate) fn ascii_bytes(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c as u8);
        } else {
            out.extend(std::iter::repeat_n(b'?', c.len_utf16()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Golden values from the oracle's `keys` mode (C# CacheKeys / Md4 / CacheHash).
    #[test]
    fn ap_data_46_md4_and_cache_hash_forms() {
        assert_eq!(Md4::hash(b"abc").to_digest_hex(), "a448017aaf21d8525fc10ae87aa6729d");
        assert_eq!(Md4::hash(&[b'x'; 1000]).to_digest_hex(), "4b4cacfefc79bf951c60620df38532dc");
        let seeded = Md4::seeded(b"USE_GPU_SKIN", 0);
        assert_eq!(seeded.to_file_name(), "8752c720b671790141ac29c82aecc608");
        assert_eq!(Md4::chain(seeded, b"1").to_file_name(), "18c7c28e2807948bdfd9bd62aee1fa26");
        // The file-name form byte-reverses each 4-byte group of the digest.
        let h = Md4::hash(b"abc");
        assert_eq!(h.to_file_name(), "7a0148a452d821afe80ac15f9d72a67a");
        assert_eq!(CacheHash::parse_file_name(&h.to_file_name()), Some(h));
        assert_eq!(CacheHash::parse_file_name("xyz"), None);
        // Incremental appends equal one shot, across block boundaries.
        let mut md = Md4::new();
        for chunk in [b"x".repeat(63), b"x".repeat(2), b"x".repeat(935)] {
            md.append(&chunk);
        }
        assert_eq!(md.finish(), Md4::hash(&[b'x'; 1000]));
    }

    #[test]
    fn ap_data_49_define_key() {
        assert!(define_key([]).is_zero());
        let k = define_key([("USE_GPU_SKIN", "1"), ("USE_SIEGE_SKINNING", "0")]);
        assert_eq!(k.to_file_name(), "0df6b566f6eab0aaff62904fc7623c56");
    }

    #[test]
    fn ap_data_50_52_xmesh_and_xanim_keys() {
        let sig = Md4::seeded(b"file bytes", 0);
        assert_eq!(sig.to_file_name(), "cfdc4dadea095a3ff86adfe8ea0827b8");
        let d = XModelLodParameters::default();
        assert_eq!(xmesh_hash(sig, d, None, None).to_file_name(), "e283110ee5cabfb45c07d32ec3fb1fc9");
        let scaled = XModelLodParameters { scale: 2.54, ..d };
        assert_eq!(xmesh_hash(sig, scaled, None, None).to_file_name(), "a5e2c5ea39558956191f54eb5f9bc0b3");
        let seeded = Md4::seeded(b"USE_GPU_SKIN", 0);
        let auto = xmesh_hash(sig, d, Some((r"model_export\a\b_lod0.xmodel_bin", seeded)), None);
        assert_eq!(auto.to_file_name(), "cd4c3beb987afb495082e0730d0ac836");
        let hybrid = AutoLodAlgo::new("hybrid-1");
        let h = xmesh_hash(sig, d, Some(("x.xmodel_bin", seeded)), hybrid.as_ref());
        assert_eq!(h.to_file_name(), "51725f0fd1d7ceb355a1c3b6d95f3846");
        assert_eq!(xanim_hash(sig, "delta", true, false, "j_spine4").to_file_name(), "293910d500aa874496eb76b8ae164de2");
        assert_eq!(xanim_hash(sig, "absolute", false, true, "").to_file_name(), "8529ae2bd33e0322cf24430a2cacb650");
    }

    #[test]
    fn ap_data_47_file_signature_is_md4_of_zero_then_bytes() -> crate::io::DataResult<()> {
        let dir = tempfile::tempdir().map_err(|e| crate::io::DataError::io("tempdir", e))?;
        let f = dir.path().join("f.bin");
        std::fs::write(&f, b"file bytes").map_err(|e| crate::io::DataError::io(&f, e))?;
        assert_eq!(file_signature_uncached(&f)?.to_file_name(), "cfdc4dadea095a3ff86adfe8ea0827b8");
        assert_eq!(Signatures::in_memory().file_signature(&f)?.to_file_name(), "cfdc4dadea095a3ff86adfe8ea0827b8");
        Ok(())
    }
}
