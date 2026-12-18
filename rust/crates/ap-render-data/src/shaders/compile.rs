//! Compiling a techset shader source the way APE does on a cache miss (C# `ShaderSourceCompiler`,
//! `ToolsGfx_CompileShaderCached`, materials.md §1.2/1.3), with the compiler itself behind [`ShaderCompiler`]: this
//! crate has no D3D, so `ap-render` hands in an implementation over `D3DCompile`.
//!
//! The recipe: `D3DCompile` flags 8 (`PACK_MATRIX_ROW_MAJOR`); the implicit macros `TOOLSGFX=1`, `USING_HLSL=1` and
//! `IS_*_SHADER` (1 for the stage, else 0), then the variant's own defines; the key's entry point and profile.
//! `#include`s resolve against the including file's folder, then the include root (`share\raw\shaders_stable_toolsgfx`),
//! and every file opened is recorded as APE's `_deps` would record it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ap_gdf::ci::{fold, lower_char};

use super::ShaderError;
use super::define::{ShaderDefine, ShaderStage};
use super::deps::{ShaderDependency, ShaderDepsFile, ShaderVariantKey};
use super::hash::{chain, seeded};
use crate::hashing::{CacheHash, file_signature_uncached};
use super::paths::{full_path, is_rooted, relative};

/// `D3DCOMPILE_PACK_MATRIX_ROW_MAJOR`: the only flag ToolsGfx compiles with (the cache's `f8`).
pub const COMPILE_FLAGS: u32 = 8;

/// Bump when the compile recipe changes, so blobs from an older recipe are not reused.
const RECIPE: &str = "apex-shader-compile 1";

/// What one `D3DCompile` call gets.
#[derive(Debug)]
pub struct CompileInput<'a> {
    /// The source file's bytes.
    pub source: &'a [u8],
    /// Its full path: the name the compiler prints in messages (`pSourceName`).
    pub source_name: &'a Path,
    pub entry_point: &'a str,
    pub profile: &'a str,
    /// Every macro, implicit ones first ([`compile_macros`]).
    pub macros: &'a [ShaderDefine],
    /// `D3DCOMPILE_*` flags: always [`COMPILE_FLAGS`].
    pub flags: u32,
}

/// A file the include handler opened for the compiler.
#[derive(Debug)]
pub struct IncludedFile {
    /// Its full path. An implementation hands this back as `parent` for the includes this file makes (D3D's
    /// `pParentData` is the buffer it returned; map it back to this path).
    pub path: PathBuf,
    pub bytes: Vec<u8>,
}

/// Resolves the `#include`s of one compile (D3D's `ID3DInclude::Open`).
pub trait ShaderIncludes {
    /// Opens `file_name` as written in the directive. `parent` is the file that includes it, or `None` for the
    /// source itself. `Err` holds the message the compile fails with.
    fn open(&mut self, file_name: &str, parent: Option<&Path>) -> Result<IncludedFile, String>;
}

/// A finished compile.
#[derive(Debug, Clone)]
pub struct CompileOutput {
    /// The DXBC container.
    pub bytecode: Vec<u8>,
    /// The compiler's messages (warnings), if it printed any.
    pub log: Option<String>,
}

/// A failed compile: the compiler's error log, if it printed one.
#[derive(Debug, Clone)]
pub struct CompileFailure {
    pub log: Option<String>,
}

/// The HLSL compiler, implemented by the D3D side (`ap-render`, over `D3DCompile` from d3dcompiler_47). An
/// implementation compiles `input` once, calling `includes` for every `#include`; it neither caches nor retries.
pub trait ShaderCompiler: Send + Sync {
    fn compile(&self, input: &CompileInput<'_>, includes: &mut dyn ShaderIncludes) -> Result<CompileOutput, CompileFailure>;
}

/// A variant compiled from its source: the DXBC, the files it came from in APE's `_deps` layout (its
/// [`code_hash`](ShaderDepsFile::code_hash) names the blob), and the compiler's warnings.
#[derive(Debug, Clone)]
pub struct CompiledVariant {
    pub dxbc: Vec<u8>,
    pub deps: ShaderDepsFile,
    pub warnings: Option<String>,
}

/// The full path of `source` (a techsetdef `source`) under the include root, or `None` when it isn't there.
pub fn find_source(include_root: &Path, source: &str) -> Option<PathBuf> {
    let rel = source.replace('/', "\\");
    let rel = rel.trim_start_matches('\\');
    if rel.is_empty() || is_rooted(rel) {
        return None;
    }
    let path = full_path(&include_root.join(rel));
    path.is_file().then_some(path)
}

/// APE's compile macro list (`ToolsGfx_BuildCompileMacros` 0x14059D5A0): the implicit macros, then the key's defines.
pub fn compile_macros(key: &ShaderVariantKey) -> Vec<ShaderDefine> {
    let is = |s: ShaderStage| if key.stage == s { "1" } else { "0" };
    let mut list = vec![
        ShaderDefine::new("TOOLSGFX", "1"),
        ShaderDefine::new("USING_HLSL", "1"),
        ShaderDefine::new("IS_VERTEX_SHADER", is(ShaderStage::Vertex)),
        ShaderDefine::new("IS_PIXEL_SHADER", is(ShaderStage::Pixel)),
        ShaderDefine::new("IS_GEOMETRY_SHADER", is(ShaderStage::Geometry)),
        ShaderDefine::new("IS_COMPUTE_SHADER", is(ShaderStage::Compute)),
        ShaderDefine::new("IS_HULL_SHADER", is(ShaderStage::Hull)),
        ShaderDefine::new("IS_DOMAIN_SHADER", is(ShaderStage::Domain)),
    ];
    list.extend(key.defines.iter().cloned());
    list
}

/// The blob key of a compiled variant: a hash of the recipe, entry, profile, define key and every source file's path
/// and signature, so an edit to the source or an include names a new blob and undoing it finds the old one.
pub fn code_hash(key: &ShaderVariantKey, root: &ShaderDependency, includes: &[ShaderDependency]) -> CacheHash {
    let mut h = seeded(crate::hashing::ascii_bytes(&format!("{RECIPE}|{}|{}", key.entry_point(), key.profile())).as_slice());
    h = chain(h, &key.define_key().0);
    for d in std::iter::once(root).chain(includes) {
        let lower: String = d.path.chars().map(lower_char).collect();
        h = chain(h, lower.as_bytes());
        h = chain(h, &d.signature.0);
    }
    h
}

/// True when every file a `_deps` file names (relative to `include_root`) still has the signature it records. A
/// missing file is a mismatch.
pub fn is_current(deps: &ShaderDepsFile, include_root: &Path) -> bool {
    deps.files().all(|d| {
        let path = include_root.join(&d.path);
        path.is_file() && file_signature_uncached(&path).is_ok_and(|s| s == d.signature)
    })
}

/// `deps` with every file's current signature and the blob key those give, or `None` when a file is gone. A blob of
/// that key, if one exists, is this variant's build of the sources as they are now (an undone edit finds its
/// earlier build).
pub fn resign(key: &ShaderVariantKey, deps: &ShaderDepsFile, include_root: &Path) -> Option<ShaderDepsFile> {
    let sign = |d: &ShaderDependency| {
        let path = include_root.join(&d.path);
        if !path.is_file() {
            return None;
        }
        Some(ShaderDependency { path: d.path.clone(), signature: file_signature_uncached(&path).ok()? })
    };
    let root = sign(&deps.root)?;
    let includes = deps.includes.iter().map(sign).collect::<Option<Vec<_>>>()?;
    let code_hash = code_hash(key, &root, &includes);
    Some(ShaderDepsFile { root, includes, code_hash })
}

/// True when every file a `_deps` file names exists under `include_root`, so the variant could be rebuilt here. Some
/// of APE's builds of shipped sources (`lit_diamonds.hlsl`) include core headers that aren't shipped; those builds
/// stay authoritative.
pub fn has_all_sources(deps: &ShaderDepsFile, include_root: &Path) -> bool {
    deps.files().all(|d| include_root.join(&d.path).is_file())
}

/// Compiles `key` from its source under `include_root` with `compiler`.
pub fn compile_source(
    compiler: &dyn ShaderCompiler,
    include_root: &Path,
    key: &ShaderVariantKey,
) -> Result<CompiledVariant, ShaderError> {
    let include_root = full_path(include_root);
    let Some(root_path) = find_source(&include_root, &key.source) else {
        return Err(ShaderError::Miss {
            key: Box::new(key.clone()),
            message: format!("Shader source {} is not under {}.", key.source, include_root.display()),
        });
    };
    let source = std::fs::read(&root_path).map_err(|e| ShaderError::io(&root_path, &e))?;
    let source_dir = root_path.parent().map(Path::to_path_buf).unwrap_or_else(|| include_root.clone());
    let mut includes = IncludeHandler::new(include_root.clone(), source_dir);
    let macros = compile_macros(key);
    let input = CompileInput {
        source: &source,
        source_name: &root_path,
        entry_point: key.entry_point(),
        profile: key.profile(),
        macros: &macros,
        flags: COMPILE_FLAGS,
    };
    let result = compiler.compile(&input, &mut includes);
    let clean = |log: Option<String>| log.map(|l| clean_log(&l, &include_root)).filter(|l| !l.trim().is_empty());
    match result {
        Ok(out) => {
            let root = ShaderDependency { path: relative(&include_root, &root_path), signature: seeded(&source) };
            let deps = includes.deps;
            let code_hash = code_hash(key, &root, &deps);
            Ok(CompiledVariant {
                dxbc: out.bytecode,
                deps: ShaderDepsFile { root, includes: deps, code_hash },
                warnings: clean(out.log).map(|l| l.trim().to_owned()),
            })
        }
        Err(fail) => {
            let log = clean(fail.log);
            let mut files = vec![root_path.clone()];
            files.extend(includes.deps.iter().map(|d| include_root.join(&d.path)));
            Err(ShaderError::Compile {
                key: Box::new(key.clone()),
                message: format!(
                    "{} ({}/{}) failed to compile:\n{}",
                    key.source,
                    key.entry_point(),
                    key.profile(),
                    log.as_deref().map_or("no compiler output", str::trim)
                ),
                files,
            })
        }
    }
}

/// The compiler prints absolute paths; the include root is noise in a preview warning.
fn clean_log(log: &str, include_root: &Path) -> String {
    let prefix = format!("{}\\", include_root.display());
    let (folded_log, folded_prefix) = (fold(log), fold(&prefix));
    let mut out = String::new();
    let mut last = 0;
    // Folding keeps every character's byte length for ASCII paths; anything else is left as written.
    if folded_log.len() == log.len() && folded_prefix.len() == prefix.len() && !prefix.is_empty() {
        let mut from = 0;
        while let Some(i) = folded_log[from..].find(&folded_prefix) {
            let at = from + i;
            out.push_str(&log[last..at]);
            last = at + prefix.len();
            from = last;
        }
    }
    out.push_str(&log[last..]);
    out.trim_end_matches('\0').to_owned()
}

/// Resolves `#include`s and records every file opened, in first-open order.
struct IncludeHandler {
    root: PathBuf,
    source_dir: PathBuf,
    deps: Vec<ShaderDependency>,
    seen: HashMap<String, ()>,
}

impl IncludeHandler {
    fn new(root: PathBuf, source_dir: PathBuf) -> Self {
        IncludeHandler { root, source_dir, deps: Vec::new(), seen: HashMap::new() }
    }
}

impl ShaderIncludes for IncludeHandler {
    fn open(&mut self, file_name: &str, parent: Option<&Path>) -> Result<IncludedFile, String> {
        let parent_dir = parent.and_then(Path::parent).map_or_else(|| self.source_dir.clone(), Path::to_path_buf);
        let rel = file_name.replace('/', "\\");
        let path = [parent_dir.join(&rel), self.root.join(&rel)].into_iter().map(|p| full_path(&p)).find(|p| p.is_file());
        let Some(path) = path else {
            return Err(format!(
                "#include \"{file_name}\" not found (looked in {} and the include root).",
                relative(&self.root, &parent_dir)
            ));
        };
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if self.seen.insert(fold(&path.to_string_lossy()), ()).is_none() {
            self.deps.push(ShaderDependency { path: relative(&self.root, &path), signature: seeded(&bytes) });
        }
        Ok(IncludedFile { path, bytes })
    }
}
