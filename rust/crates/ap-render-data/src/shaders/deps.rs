//! What names a cached shader variant and what its `_deps` file records (C# `ShaderVariantKey`, `ShaderDependency`,
//! `ShaderDepsFile`), and the blob payload around the DXBC.

use std::fmt;

use ap_gdf::ci::lower_char;

use super::ShaderError;
use super::define::{ShaderDefine, ShaderStage};
use super::hash::{CacheHash, ascii_bytes, define_key};

/// One compiled shader variant in the ToolsGfx cache.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ShaderVariantKey {
    /// The HLSL source as a techsetdef or APE names it (`gbuffer_lit.hlsl`, `ToolsGfx/deferred_lighting.hlsl`).
    /// Only its lower-cased file name picks the cache folder.
    pub source: String,
    pub stage: ShaderStage,
    /// The caller's ordered define list, without the implicit `TOOLSGFX`/`USING_HLSL`/`IS_*` macros.
    pub defines: Vec<ShaderDefine>,
    /// The entry point; `None` is `<stage>_main`.
    pub entry: Option<String>,
    /// The profile; `None` is `<stage>_5_0`.
    pub target: Option<String>,
}

impl ShaderVariantKey {
    pub fn new(source: impl Into<String>, stage: ShaderStage, defines: Vec<ShaderDefine>) -> Self {
        ShaderVariantKey { source: source.into(), stage, defines, entry: None, target: None }
    }

    pub fn entry_point(&self) -> &str {
        self.entry.as_deref().unwrap_or(self.stage.default_entry())
    }

    pub fn profile(&self) -> &str {
        self.target.as_deref().unwrap_or(self.stage.target())
    }

    /// The cache folder: the source's file name, lower-cased.
    pub fn cache_folder(&self) -> String {
        let s = self.source.replace('\\', "/");
        let name = s.rsplit(['/', ':']).next().unwrap_or("");
        name.chars().map(lower_char).collect()
    }

    /// The `_deps` key ([`define_key`]).
    pub fn define_key(&self) -> CacheHash {
        define_key(&self.defines)
    }
}

impl fmt::Display for ShaderVariantKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let defines: Vec<String> = self.defines.iter().map(ToString::to_string).collect();
        write!(f, "{}:{}/{} [{}]", self.cache_folder(), self.entry_point(), self.profile(), defines.join(", "))
    }
}

/// A file a `_deps` file records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderDependency {
    /// The path relative to the shader source root, e.g. `toolsgfx\globals.hlsl`.
    pub path: String,
    /// `MD4(u32 0 || file bytes)` of the file when the variant was compiled.
    pub signature: CacheHash,
}

/// A parsed `*_deps.lz4`: `char root[256]; u8 sig[16]; u32 n; { char path[256]; u8 sig[16]; }[n]; u8 codeHash[16]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderDepsFile {
    pub root: ShaderDependency,
    pub includes: Vec<ShaderDependency>,
    /// The key naming the blob.
    pub code_hash: CacheHash,
}

const ENTRY: usize = 272;

impl ShaderDepsFile {
    /// Parses a decompressed `_deps` payload; `label` names it in errors.
    pub fn parse(data: &[u8], label: &str) -> Result<ShaderDepsFile, ShaderError> {
        let bad = |what: String| ShaderError::InvalidData(format!("{label}: {what}"));
        let entry = |at: usize| -> Result<ShaderDependency, ShaderError> {
            let bytes = data
                .get(at..at + ENTRY)
                .ok_or_else(|| bad(format!("read of {ENTRY} bytes at 0x{at:x} runs past the end (length {}).", data.len())))?;
            Ok(ShaderDependency { path: fixed_string(&bytes[..256]), signature: hash_at(&bytes[256..]) })
        };
        let root = entry(0)?;
        let count_at = ENTRY;
        let n = data
            .get(count_at..count_at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or_else(|| bad(format!("read of 4 bytes at 0x{count_at:x} runs past the end (length {}).", data.len())))?
            as usize;
        let remaining = data.len() - (count_at + 4);
        if n > remaining / ENTRY {
            return Err(bad(format!(
                "count {n} x {ENTRY} B at 0x{count_at:x} exceeds the remaining {remaining} bytes."
            )));
        }
        let mut includes = Vec::with_capacity(n);
        for i in 0..n {
            includes.push(entry(count_at + 4 + i * ENTRY)?);
        }
        let code_at = count_at + 4 + n * ENTRY;
        let code = data
            .get(code_at..code_at + 16)
            .ok_or_else(|| bad(format!("read of 16 bytes at 0x{code_at:x} runs past the end (length {}).", data.len())))?;
        if code_at + 16 != data.len() {
            return Err(bad(format!("parsed {} of {} bytes; layout mismatch.", code_at + 16, data.len())));
        }
        Ok(ShaderDepsFile { root, includes, code_hash: hash_at(code) })
    }

    /// The `_deps` bytes ([`parse`](Self::parse) reads them back).
    pub fn serialize(&self) -> Result<Vec<u8>, ShaderError> {
        let mut buf = vec![0u8; ENTRY + 4 + ENTRY * self.includes.len() + 16];
        let mut o = 0;
        let mut entry = |d: &ShaderDependency, o: &mut usize| -> Result<(), ShaderError> {
            let name = ascii_bytes(&d.path);
            if name.len() > 255 {
                return Err(ShaderError::InvalidData(format!(
                    "Shader dependency path is longer than 255 characters: {}",
                    d.path
                )));
            }
            buf[*o..*o + name.len()].copy_from_slice(&name);
            buf[*o + 256..*o + 272].copy_from_slice(&d.signature.0);
            *o += ENTRY;
            Ok(())
        };
        entry(&self.root, &mut o)?;
        let count_at = o;
        o += 4;
        for d in &self.includes {
            entry(d, &mut o)?;
        }
        buf[count_at..count_at + 4].copy_from_slice(&(self.includes.len() as u32).to_le_bytes());
        buf[o..o + 16].copy_from_slice(&self.code_hash.0);
        Ok(buf)
    }

    /// The root file, then every include, in the order the deps file lists them.
    pub fn files(&self) -> impl Iterator<Item = &ShaderDependency> {
        std::iter::once(&self.root).chain(&self.includes)
    }
}

fn hash_at(b: &[u8]) -> CacheHash {
    let mut h = [0u8; 16];
    h.copy_from_slice(&b[..16]);
    CacheHash(h)
}

/// A NUL-padded ASCII field (.NET's ASCII decoder: bytes above 0x7F read as `?`).
pub(crate) fn fixed_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    ascii_string(&bytes[..end])
}

pub(crate) fn ascii_string(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| if b < 0x80 { char::from(b) } else { '?' }).collect()
}

/// The DXBC container in a blob payload (`u32 dxbcSize` then the container). The container's own size field (at 24)
/// is authoritative; the prefix normally equals it.
pub fn extract_dxbc(payload: &[u8], label: &str) -> Result<Vec<u8>, ShaderError> {
    if payload.len() < 8 + 32 || &payload[4..8] != b"DXBC" {
        return Err(ShaderError::InvalidData(format!("No DXBC container in {label}.")));
    }
    let at = 4 + 24;
    let size = i32::from_le_bytes([payload[at], payload[at + 1], payload[at + 2], payload[at + 3]]);
    match usize::try_from(size) {
        Ok(n) if n > 0 && n <= payload.len() - 4 => Ok(payload[4..4 + n].to_vec()),
        _ => Err(ShaderError::InvalidData(format!("DXBC size {size} out of range in {label}."))),
    }
}
