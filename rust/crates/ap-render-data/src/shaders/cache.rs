//! The two-level lookup into APE's shader cache, with Apex's own cache and the compile fallback behind it (C#
//! `ShaderCache`, materials.md §1.2):
//!
//! ```text
//! deps : <folder>/<entry>_<target>_<DEFINEKEY>_deps.lz4   -> codeHash
//! blob : <folder>/<entry>_<target>_<CODEHASH>.lz4         -> u32 size + DXBC
//! ```
//!
//! A variant whose source is under `share\raw\shaders_stable_toolsgfx` (a custom shader; the core sources aren't
//! shipped) is compiled from it when no cache has a current build, as APE does on a miss. Lookup order: APE's cache
//! (as is when there is no source; with a source, only while every file its `_deps` names is unchanged), then Apex's
//! cache (same layout and check), then compile, writing to Apex's cache only. An edit to a source or an include
//! therefore recompiles on the next load, and a memoised source-backed variant re-checks its files' write times and
//! sizes on every load. Thread-safe; loaded binaries are memoised.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Instant, SystemTime};

use super::compile::{ShaderCompiler, compile_source, find_source, has_all_sources, is_current, resign};
use super::deps::{ShaderDepsFile, ShaderVariantKey, extract_dxbc};
use super::dxbc::{DxbcError, DxbcReflection};
use super::hash::CacheHash;
use super::ShaderError;
use crate::io::{lz4_read_file, lz4_write_file};

/// Where a cached variant came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShaderOrigin {
    /// APE's cache under the install's `share\assetconvert\ToolsGfx` (read only).
    Ape,
    /// Apex's cache, compiled by Apex in an earlier session (or earlier in this one, before an edit was undone).
    ApexCache,
    /// Compiled by Apex just now, and written to Apex's cache.
    ApexCompiled,
}

/// Which caches the shader cache may use (C# `CachePolicy`; `APEX_TOOLSGFX_CACHE` picks one for testing, which is
/// the caller's to read).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShaderCachePolicy {
    pub use_ape_cache: bool,
    pub use_apex_cache: bool,
    /// Compile a custom source that no cache has a current build of.
    pub compile_missing: bool,
}

impl Default for ShaderCachePolicy {
    fn default() -> Self {
        ShaderCachePolicy { use_ape_cache: true, use_apex_cache: true, compile_missing: true }
    }
}

impl ShaderCachePolicy {
    /// The policy `APEX_TOOLSGFX_CACHE` names: `apex-only` ignores APE's cache, `ape-only` never compiles,
    /// `no-apex-cache` always recompiles (still writing the result); anything else is the default.
    pub fn from_setting(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "apex-only" => ShaderCachePolicy { use_ape_cache: false, ..Self::default() },
            "ape-only" => ShaderCachePolicy { use_apex_cache: false, compile_missing: false, ..Self::default() },
            "no-apex-cache" => ShaderCachePolicy { use_apex_cache: false, ..Self::default() },
            _ => Self::default(),
        }
    }
}

/// Where the shader cache reads and writes.
#[derive(Clone, Debug)]
pub struct ShaderCachePaths {
    /// APE's cache: `<install>\share\assetconvert\ToolsGfx\shaders_modtools\v14\f8`.
    pub ape: PathBuf,
    /// The shader source root: `<install>\share\raw\shaders_stable_toolsgfx`.
    pub sources: PathBuf,
    /// Apex's cache: `<ToolsGfxCache>\shaders_modtools\v14\f8`.
    pub apex: PathBuf,
}

impl ShaderCachePaths {
    /// The paths for an install root and Apex's cache root (`%LOCALAPPDATA%\Apex\ToolsGfxCache`).
    pub fn for_install(install_root: &Path, apex_cache_root: &Path) -> Self {
        let sub = |root: &Path| root.join("shaders_modtools").join("v14").join("f8");
        ShaderCachePaths {
            ape: sub(&install_root.join("share").join("assetconvert").join("ToolsGfx")),
            sources: install_root.join("share").join("raw").join("shaders_stable_toolsgfx"),
            apex: sub(apex_cache_root),
        }
    }
}

/// A cached variant resolved to DXBC.
#[derive(Debug)]
pub struct ShaderBinary {
    pub key: ShaderVariantKey,
    /// The DXBC container, ready for `ID3D11Device::Create*Shader`.
    pub dxbc: Vec<u8>,
    /// The define-list key naming the `_deps` file.
    pub define_key: CacheHash,
    /// The code key naming the blob (shared by every stage of one program).
    pub code_key: CacheHash,
    pub deps_path: PathBuf,
    pub blob_path: PathBuf,
    pub deps: ShaderDepsFile,
    pub origin: ShaderOrigin,
    /// The compiler's warnings when Apex compiled this variant just now.
    pub compile_warnings: Option<String>,
    /// How long the compile took, when Apex compiled it just now.
    pub compile_ms: Option<f64>,
    /// The source files it was built from (full paths): none for a core shader. A caller that keeps what it built
    /// from shaders rebuilds it when one changes (C# `ShaderCache.RecordSources`).
    pub sources: Vec<PathBuf>,
    reflection: OnceLock<Result<DxbcReflection, DxbcError>>,
}

impl ShaderBinary {
    /// The DXBC's reflection, parsed on first use (a variant is bound by every technique that uses it).
    pub fn reflection(&self) -> Result<&DxbcReflection, DxbcError> {
        self.reflection.get_or_init(|| DxbcReflection::parse(&self.dxbc)).as_ref().map_err(Clone::clone)
    }
}

/// A file a variant was built from, as it was then: its write time and size (`None` when it was missing).
type Stamp = (PathBuf, Option<(SystemTime, u64)>);

fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file)?;
    Some((m.modified().ok()?, m.len()))
}

struct Loaded {
    binary: Arc<ShaderBinary>,
    stamps: Vec<Stamp>,
}

impl Loaded {
    fn is_current(&self) -> bool {
        self.stamps.iter().all(|(path, stamp)| stamp.is_some() && stamp_of(path) == *stamp)
    }
}

/// The shader cache. Share one per install; [`load`](Self::load) is thread-safe.
pub struct ShaderCache {
    paths: ShaderCachePaths,
    policy: ShaderCachePolicy,
    compiler: Option<Arc<dyn ShaderCompiler>>,
    loaded: Mutex<HashMap<String, Arc<Mutex<Option<Loaded>>>>>,
}

impl ShaderCache {
    /// A cache over `paths`. Without a `compiler`, a variant that would be compiled is a miss.
    pub fn new(paths: ShaderCachePaths, policy: ShaderCachePolicy, compiler: Option<Arc<dyn ShaderCompiler>>) -> Self {
        ShaderCache { paths, policy, compiler, loaded: Mutex::new(HashMap::new()) }
    }

    pub fn paths(&self) -> &ShaderCachePaths {
        &self.paths
    }

    pub fn policy(&self) -> ShaderCachePolicy {
        self.policy
    }

    /// The `_deps` file a variant would use in APE's cache, whether or not it exists.
    pub fn deps_path(&self, key: &ShaderVariantKey) -> PathBuf {
        deps_path_in(&self.paths.ape, key, key.define_key())
    }

    /// True when the variant's `_deps` file exists in APE's cache.
    pub fn contains(&self, key: &ShaderVariantKey) -> bool {
        self.deps_path(key).is_file()
    }

    /// The variant's source file under the source root, or `None` (always, for the core shaders).
    pub fn find_source(&self, key: &ShaderVariantKey) -> Option<PathBuf> {
        find_source(&self.paths.sources, &key.source)
    }

    /// Loads a variant's DXBC, compiling it from its source when no cache holds a current build.
    pub fn load(&self, key: &ShaderVariantKey) -> Result<Arc<ShaderBinary>, ShaderError> {
        let define_key = key.define_key();
        let memo = format!("{}|{}|{}|{}", key.cache_folder(), key.entry_point(), key.profile(), define_key);
        let slot = {
            let mut map = self.loaded.lock().unwrap_or_else(PoisonError::into_inner);
            map.entry(memo).or_default().clone()
        };
        let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(hit) = slot.as_ref().filter(|l| l.is_current()) {
            return Ok(hit.binary.clone());
        }
        let loaded = self.load_uncached(key, define_key)?;
        let binary = loaded.binary.clone();
        *slot = Some(loaded);
        Ok(binary)
    }

    fn load_uncached(&self, key: &ShaderVariantKey, define_key: CacheHash) -> Result<Loaded, ShaderError> {
        let source = self.find_source(key);
        let folder = self.paths.ape.join(key.cache_folder());
        let deps_path = deps_path_in(&self.paths.ape, key, define_key);

        // APE's cache: as is when its build can't be redone here (the core shaders: no source, or headers that
        // aren't shipped), else only while every file its _deps names is unchanged.
        let mut ape_stale = false;
        if self.policy.use_ape_cache && deps_path.is_file() {
            let deps = read_deps(&deps_path)?;
            let blob = blob_path(&folder, key, deps.code_hash);
            let rebuildable = source.is_some() && has_all_sources(&deps, &self.paths.sources);
            if !rebuildable || is_current(&deps, &self.paths.sources) {
                if blob.is_file() {
                    let stamps = if rebuildable { self.stamps(&deps) } else { Vec::new() };
                    let mut binary = binary(key, define_key, deps_path, blob, deps, ShaderOrigin::Ape)?;
                    binary.sources = stamps.iter().map(|(p, _)| p.clone()).collect();
                    return Ok(Loaded { binary: Arc::new(binary), stamps });
                }
                if !rebuildable {
                    return Err(miss(
                        key,
                        format!(
                            "Shader variant {key} has a deps file ({}) but its bytecode blob {} is missing (stale cache \
                             entry). Re-open the asset in APE to rebuild it.",
                            file_name(&deps_path),
                            file_name(&blob)
                        ),
                    ));
                }
            } else {
                ape_stale = true;
            }
        }
        if source.is_none() {
            return Err(miss(key, self.describe_miss(key, &folder, &deps_path)));
        }
        let compiler = match &self.compiler {
            Some(c) if self.policy.compile_missing => c.clone(),
            _ => {
                let why = if self.policy.compile_missing { "there is no shader compiler" } else { "compiling is off (APEX_TOOLSGFX_CACHE)" };
                let stale = if ape_stale { " (APE's build predates its source)" } else { "" };
                return Err(miss(key, format!("Shader variant {key} is not cached{stale} and {why}.")));
            }
        };

        // Apex's cache, then compile.
        let apex_folder = self.paths.apex.join(key.cache_folder());
        let apex_deps = apex_folder.join(file_name(&deps_path));
        if self.policy.use_apex_cache
            && apex_deps.is_file()
            && let Some(hit) = self.apex_cache_hit(key, define_key, &apex_folder, &apex_deps)?
        {
            return Ok(hit);
        }

        let clock = Instant::now();
        let compiled = compile_source(compiler.as_ref(), &self.paths.sources, key)?;
        // The blob is named after the sources it came from, so it goes first; the deps file then points at it.
        let new_blob = blob_path(&apex_folder, key, compiled.deps.code_hash);
        let mut payload = Vec::with_capacity(4 + compiled.dxbc.len());
        payload.extend_from_slice(&(compiled.dxbc.len() as u32).to_le_bytes());
        payload.extend_from_slice(&compiled.dxbc);
        lz4_write_file(&new_blob, &payload).map_err(|e| ShaderError::write(&new_blob, e))?;
        lz4_write_file(&apex_deps, &compiled.deps.serialize()?).map_err(|e| ShaderError::write(&apex_deps, e))?;
        let stamps = self.stamps(&compiled.deps);
        let binary = ShaderBinary {
            key: key.clone(),
            dxbc: compiled.dxbc,
            define_key,
            code_key: compiled.deps.code_hash,
            deps_path: apex_deps,
            blob_path: new_blob,
            deps: compiled.deps,
            origin: ShaderOrigin::ApexCompiled,
            compile_warnings: compiled.warnings,
            compile_ms: Some(clock.elapsed().as_secs_f64() * 1000.0),
            sources: stamps.iter().map(|(p, _)| p.clone()).collect(),
            reflection: OnceLock::new(),
        };
        Ok(Loaded { binary: Arc::new(binary), stamps })
    }

    /// A current build in Apex's cache, if there is one. A damaged entry is `None` (it is rebuilt).
    fn apex_cache_hit(
        &self,
        key: &ShaderVariantKey,
        define_key: CacheHash,
        folder: &Path,
        deps_path: &Path,
    ) -> Result<Option<Loaded>, ShaderError> {
        let Ok(mut deps) = read_deps(deps_path) else { return Ok(None) };
        let mut current = is_current(&deps, &self.paths.sources);
        // Sources edited since: the build of their current contents may still be there (an edit undone).
        if !current
            && let Some(now) = resign(key, &deps, &self.paths.sources)
            && blob_path(folder, key, now.code_hash).is_file()
        {
            let bytes = now.serialize()?;
            lz4_write_file(deps_path, &bytes).map_err(|e| ShaderError::write(deps_path, e))?;
            (deps, current) = (now, true);
        }
        let blob = blob_path(folder, key, deps.code_hash);
        if !current || !blob.is_file() {
            return Ok(None);
        }
        let stamps = self.stamps(&deps);
        match binary(key, define_key, deps_path.to_path_buf(), blob, deps, ShaderOrigin::ApexCache) {
            Ok(mut b) => {
                b.sources = stamps.iter().map(|(p, _)| p.clone()).collect();
                Ok(Some(Loaded { binary: Arc::new(b), stamps }))
            }
            Err(ShaderError::InvalidData(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn stamps(&self, deps: &ShaderDepsFile) -> Vec<Stamp> {
        deps.files()
            .map(|d| {
                let path = super::paths::full_path(&self.paths.sources.join(&d.path));
                let stamp = stamp_of(&path);
                (path, stamp)
            })
            .collect()
    }

    /// The define keys of every variant APE cached for a source and entry (for diagnostics).
    pub fn enumerate_define_keys(&self, source: &str, stage: super::ShaderStage, entry: Option<&str>) -> Vec<CacheHash> {
        let mut probe = ShaderVariantKey::new(source, stage, Vec::new());
        probe.entry = entry.map(str::to_owned);
        let folder = self.paths.ape.join(probe.cache_folder());
        let prefix = format!("{}_{}_", probe.entry_point(), probe.profile());
        let Ok(dir) = std::fs::read_dir(&folder) else { return Vec::new() };
        let mut names: Vec<String> = dir.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
        names.sort();
        names
            .iter()
            .filter(|n| {
                n.len() >= prefix.len() + 9 && n[..prefix.len()].eq_ignore_ascii_case(&prefix) && n.to_ascii_lowercase().ends_with("_deps.lz4")
            })
            .filter_map(|n| n.get(prefix.len()..prefix.len() + 32).and_then(CacheHash::parse_file_name))
            .collect()
    }

    fn describe_miss(&self, key: &ShaderVariantKey, folder: &Path, deps_path: &Path) -> String {
        if !folder.is_dir() {
            return format!(
                "Shader variant {key}: no cache folder '{}' under {}. APE has never compiled this source on this machine.",
                key.cache_folder(),
                self.paths.ape.display()
            );
        }
        let variants = self.enumerate_define_keys(&key.source, key.stage, key.entry.as_deref()).len();
        format!(
            "Shader variant {key} is not cached: {} is missing ({variants} other {}/{} variant(s) exist in '{}'). \
             Preview the asset once in APE so it compiles this define set, or check the define order.",
            file_name(deps_path),
            key.entry_point(),
            key.profile(),
            key.cache_folder()
        )
    }
}

fn miss(key: &ShaderVariantKey, message: String) -> ShaderError {
    ShaderError::Miss { key: Box::new(key.clone()), message }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn deps_path_in(root: &Path, key: &ShaderVariantKey, define_key: CacheHash) -> PathBuf {
    root.join(key.cache_folder())
        .join(format!("{}_{}_{}_deps.lz4", key.entry_point(), key.profile(), define_key.to_file_name()))
}

fn blob_path(folder: &Path, key: &ShaderVariantKey, code_hash: CacheHash) -> PathBuf {
    folder.join(format!("{}_{}_{}.lz4", key.entry_point(), key.profile(), code_hash.to_file_name()))
}

fn read_deps(path: &Path) -> Result<ShaderDepsFile, ShaderError> {
    let label = path.display().to_string();
    let data = lz4_read_file(path).map_err(|e| ShaderError::InvalidData(e.to_string()))?;
    ShaderDepsFile::parse(&data, &label)
}

fn binary(
    key: &ShaderVariantKey,
    define_key: CacheHash,
    deps_path: PathBuf,
    blob_path: PathBuf,
    deps: ShaderDepsFile,
    origin: ShaderOrigin,
) -> Result<ShaderBinary, ShaderError> {
    let label = blob_path.display().to_string();
    let payload = lz4_read_file(&blob_path).map_err(|e| ShaderError::InvalidData(e.to_string()))?;
    Ok(ShaderBinary {
        key: key.clone(),
        dxbc: extract_dxbc(&payload, &label)?,
        define_key,
        code_key: deps.code_hash,
        deps_path,
        blob_path,
        deps,
        origin,
        compile_warnings: None,
        compile_ms: None,
        sources: Vec::new(),
        reflection: OnceLock::new(),
    })
}

/// A variant read straight from a deps file and its blob, bypassing lookups (the corpus tests walk every entry).
pub fn read_cached_entry(deps_path: &Path) -> Result<(ShaderDepsFile, Option<Vec<u8>>), ShaderError> {
    let deps = read_deps(deps_path)?;
    let name = file_name(deps_path);
    let Some(stem) = name.strip_suffix("_deps.lz4") else {
        return Err(ShaderError::InvalidData(format!("{name} is not a deps file.")));
    };
    // <entry>_<target>_<DEFINEKEY>: the blob shares the entry and target.
    let prefix = stem.get(..stem.len().saturating_sub(32)).unwrap_or("");
    let blob = deps_path.with_file_name(format!("{prefix}{}.lz4", deps.code_hash.to_file_name()));
    if !blob.is_file() {
        return Ok((deps, None));
    }
    let label = blob.display().to_string();
    let payload = lz4_read_file(&blob).map_err(|e| ShaderError::InvalidData(e.to_string()))?;
    Ok((deps, Some(extract_dxbc(&payload, &label)?)))
}
