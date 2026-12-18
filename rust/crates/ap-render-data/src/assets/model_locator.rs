//! Finds the xmesh / xbin / xanim cache files of a source asset (C# `ModelCacheLocator`; asset_caches.md 6.2-6.4).
//! Lookup order (conversion.md 4): APE's cache by exact hash, then Apex's cache, then convert the source now and write
//! it to Apex's cache, then APE's newest file by name (stale, source edited since). Conversion runs synchronously on the
//! calling thread: call from a worker, never the UI thread.
//!
//! Everything that needs the cache pipeline is behind `LocatorBackend`: the cache keys (hashes of the source files and
//! the GDT values) and the converters. The locator keeps what is its own: the folder layout, the order, the policy, the
//! stale-file rules and the auto-LOD bookkeeping.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use ap_gdt::parse::fold_key;

use super::stock::StockCache;
pub use crate::conversion::{CacheOrigin, CachePolicy};

/// How a cache file was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheMatch {
    /// The recomputed hash names an existing file: it is exactly what APE would load (from APE's cache, or produced by
    /// Apex's converter, see `CacheLocation::origin`).
    Exact,
    /// No file with the computed hash (or no hash inputs): newest file with the right name used.
    ByName,
}

/// A located cache file.
#[derive(Clone, Debug)]
pub struct CacheLocation {
    pub path: PathBuf,
    pub match_kind: CacheMatch,
    /// The hash (32-digit file-name form) the file should carry, when the source could be hashed.
    pub expected_hash: Option<String>,
    /// APE's cache, Apex's cache, or converted by Apex just now.
    pub origin: CacheOrigin,
    /// The decompressed payload when this lookup converted the file just now (the same bytes as the file), so the caller
    /// can parse it without reading it back; `None` otherwise.
    pub payload: Option<Vec<u8>>,
}

impl CacheLocation {
    /// True when the file was produced by Apex's converter (now or in an earlier session).
    pub fn is_from_apex(&self) -> bool {
        self.origin != CacheOrigin::Ape
    }

    fn new(path: PathBuf, match_kind: CacheMatch, expected_hash: Option<String>, origin: CacheOrigin) -> CacheLocation {
        CacheLocation { path, match_kind, expected_hash, origin, payload: None }
    }
}

/// A cache file name and the key (32-digit hash text) it carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyedFile {
    pub file: String,
    pub hash: String,
}

/// The inputs of an xanim cache (the GDT xanim values and the two source files).
#[derive(Clone, Debug)]
pub struct XAnimQuery<'a> {
    /// xanim asset name (folder and file prefix).
    pub anim_name: &'a str,
    /// Absolute path of the `.xanim_bin`.
    pub anim_bin: &'a Path,
    /// GDT `type` (`delta`, `relative`, `absolute`, `additive`).
    pub type_: &'a str,
    pub looping: bool,
    pub use_bones: bool,
    /// GDT `node` (usually empty).
    pub node: &'a str,
    /// Target model name (GDT `model` stem or the preview model).
    pub model_name: &'a str,
    /// Absolute path of the target model's `.xmodel_bin`.
    pub model_bin: &'a Path,
}

/// What to convert into Apex's cache.
pub enum ConvertJob<'a, P> {
    XMesh { bin: &'a Path, params: &'a P, percent: u32, autogen_source: Option<&'a str> },
    XBin { bin: &'a Path },
    XAnim(&'a XAnimQuery<'a>),
}

/// A conversion's result.
pub struct Converted {
    pub path: PathBuf,
    pub origin: CacheOrigin,
    pub payload: Option<Vec<u8>>,
}

/// The cache pipeline as the locator uses it: cache keys, and the converters that write into Apex's cache.
pub trait LocatorBackend {
    /// The GDT xmodel values that feed the xmesh key (C# `XModelLodParameters`).
    type Params;
    /// An alternative auto-LOD decimator (C# `AutoLodAlgo`).
    type Algo;

    /// The xmesh key (`CacheKeys.XMeshHash`) of a source file that exists, with the autogen source's signature chained
    /// when given.
    /// `None` when a source can't be read, in which case only the by-name steps can answer.
    fn xmesh_key(&self, bin: &Path, params: &Self::Params, autogen_source: Option<&str>) -> Option<String>;

    /// The xmesh key of an auto LOD made by `algo` (`CacheKeys.XMeshHash` with the algorithm's tag).
    fn auto_lod_key(&self, source_bin: &Path, params: &Self::Params, algo: &Self::Algo) -> Option<String>;

    /// The marker of `algo` in a cache file name (`lodh1` for `hybrid-1`).
    fn algo_marker(&self, algo: &Self::Algo) -> String;

    /// The xbin key (`CacheKeys.FileSignature` of the xmodel_bin).
    fn xbin_key(&self, bin: &Path) -> Option<String>;

    /// The file name and anim hash of an xanim cache (`XAnimConverter.CacheFileName`).
    fn xanim_file(&self, query: &XAnimQuery<'_>) -> Option<KeyedFile>;

    /// Converts into Apex's cache at `dest` (or hands back the file already there unless `reconvert`). Any error means
    /// "not available": the locator moves on.
    fn convert(&self, job: &ConvertJob<'_, Self::Params>, dest: &Path, label: &str, reconvert: bool) -> Result<Converted, String>;
}

/// The cache folders the locator reads.
#[derive(Clone, Debug)]
pub struct CacheDirs {
    /// APE's `xmeshes\v39`, `xbins\v1`, `xanims\v11`.
    pub ape_xmesh: PathBuf,
    pub ape_xbin: PathBuf,
    pub ape_xanim: PathBuf,
    /// Apex's own cache, laid out the same.
    pub apex_xmesh: PathBuf,
    pub apex_xbin: PathBuf,
    pub apex_xanim: PathBuf,
    /// `model_export` and `xanim_export`, where GDT `filename` values are rooted.
    pub model_export: PathBuf,
    pub xanim_export: PathBuf,
}

pub struct ModelCacheLocator<B: LocatorBackend> {
    dirs: CacheDirs,
    backend: B,
    policy: CachePolicy,
    stock_xmesh: Option<PathBuf>,
    stock_xbin: Option<PathBuf>,
}

impl<B: LocatorBackend> ModelCacheLocator<B> {
    /// `stock` is searched by name after everything else (no source to hash).
    pub fn new(dirs: CacheDirs, backend: B, policy: CachePolicy, stock: Option<&StockCache>) -> ModelCacheLocator<B> {
        ModelCacheLocator {
            dirs,
            backend,
            policy,
            stock_xmesh: stock.map(|s| s.xmesh_cache_dir().to_path_buf()),
            stock_xbin: stock.map(|s| s.xbin_cache_dir().to_path_buf()),
        }
    }

    pub fn dirs(&self) -> &CacheDirs {
        &self.dirs
    }

    /// The pipeline behind the locator (to read its conversion log).
    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn policy(&self) -> CachePolicy {
        self.policy
    }

    /// The cache folder name of an xmodel_bin: its file stem, lower-cased.
    pub fn xmodel_name(xmodel_bin_path: &Path) -> String {
        xmodel_bin_path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default()
    }

    /// Resolves a GDT xmodel `filename`-style value (relative to `model_export`) to an absolute path.
    pub fn resolve_model_export_path(&self, gdt_value: &str) -> PathBuf {
        resolve_under(&self.dirs.model_export, gdt_value)
    }

    /// Resolves a GDT xanim `filename` value (relative to `xanim_export`) to an absolute path.
    pub fn resolve_xanim_export_path(&self, gdt_value: &str) -> PathBuf {
        resolve_under(&self.dirs.xanim_export, gdt_value)
    }

    /// Locates the xmesh cache of one LOD, `xmeshes\v39\<xmodelName>\pct<P>_<hash>.lz4`, converting the xmodel_bin into
    /// Apex's cache when neither cache has it (authored LODs only; autogen LODs, P < 100, are not converted).
    ///
    /// `xmodel_bin_path` is the LOD's file (for autogen LODs: the LOD0 file); `percent` is 100 for authored LODs, else the
    /// autogen percent; `autogen_source_path` is, for autogen LODs built from another file, that LOD0 path string as APE
    /// stores it.
    pub fn find_xmesh(
        &self,
        xmodel_bin_path: &Path,
        params: &B::Params,
        percent: u32,
        autogen_source_path: Option<&str>,
    ) -> Option<CacheLocation> {
        let name = Self::xmodel_name(xmodel_bin_path);
        let dir = self.dirs.ape_xmesh.join(&name);
        let mut expected = None;
        if xmodel_bin_path.is_file()
            && let Some(hash) = self.backend.xmesh_key(xmodel_bin_path, params, autogen_source_path)
        {
            let file = format!("pct{percent}_{hash}.lz4");
            expected = Some(hash);
            let exact = dir.join(&file);
            if self.policy.use_ape_cache && exact.is_file() {
                return Some(CacheLocation::new(exact, CacheMatch::Exact, expected, CacheOrigin::Ape));
            }
            let label = format!("{} ({percent}%)", file_name_of(xmodel_bin_path));
            let job = (percent == 100).then_some(ConvertJob::XMesh { bin: xmodel_bin_path, params, percent, autogen_source: autogen_source_path });
            if let Some(c) = self.apex_entry(&self.dirs.apex_xmesh.join(&name).join(&file), &label, job, expected.clone()) {
                return Some(c);
            }
        }
        let pattern = format!("pct{percent}_*.lz4");
        let ape = if self.policy.use_ape_cache { newest(&dir, &pattern, expected.clone()) } else { None };
        ape.or_else(|| self.stock_xmesh.as_ref().and_then(|s| newest(&s.join(&name), &pattern, expected.clone())))
    }

    /// Locates the xmesh of an auto-generated LOD. With no `algo`: APE's own (stock decimation) cache, as `find_xmesh`
    /// finds it, never converted. With one (Dragon's hybrid): only a cache made by that algorithm for exactly these
    /// inputs, `auto_lod_file_name` in Apex's cache or APE's, then a file Dragon reported for that name
    /// (`remember_auto_lod`), never a stock or stale one. `None` when there is none.
    ///
    /// `source_bin_path` is the LOD's source `.xmodel_bin` (the previous LOD's file).
    pub fn find_autogen_xmesh(
        &self,
        source_bin_path: &Path,
        params: &B::Params,
        percent: u32,
        algo: Option<&B::Algo>,
    ) -> Option<CacheLocation> {
        let Some(algo) = algo else {
            return self.find_xmesh(source_bin_path, params, percent, None);
        };
        let keyed = self.auto_lod_file_name(source_bin_path, params, percent, algo)?;
        let folder = Self::xmodel_name(source_bin_path);
        let dirs = [
            self.policy.use_apex_cache.then_some((&self.dirs.apex_xmesh, CacheOrigin::ApexCache)),
            self.policy.use_ape_cache.then_some((&self.dirs.ape_xmesh, CacheOrigin::Ape)),
        ];
        for (dir, origin) in dirs.into_iter().flatten() {
            let path = dir.join(&folder).join(&keyed.file);
            if longer_than_header(&path) {
                return Some(CacheLocation::new(path, CacheMatch::Exact, Some(keyed.hash.clone()), origin));
            }
        }
        let known = known_auto_lods().lock().ok()?.get(&known_key(&folder, &keyed.file)).cloned()?;
        longer_than_header(&known).then(|| CacheLocation::new(known, CacheMatch::Exact, Some(keyed.hash), CacheOrigin::ApexCache))
    }

    /// `pct<P>_<marker>_<hash>.lz4` of an auto LOD made by `algo` and its key; `None` when the source file is missing.
    pub fn auto_lod_file_name(&self, source_bin_path: &Path, params: &B::Params, percent: u32, algo: &B::Algo) -> Option<KeyedFile> {
        if !source_bin_path.is_file() {
            return None;
        }
        let hash = self.backend.auto_lod_key(source_bin_path, params, algo)?;
        Some(KeyedFile { file: format!("pct{percent}_{}_{hash}.lz4", self.backend.algo_marker(algo)), hash })
    }

    /// Records where Dragon wrote the auto LOD Apex expects at `source_bin_path`/`percent`, so `find_autogen_xmesh` finds
    /// it even when Dragon keeps it outside Apex's and APE's caches.
    pub fn remember_auto_lod(&self, source_bin_path: &Path, params: &B::Params, percent: u32, algo: &B::Algo, cache_path: &Path) {
        if let Some(name) = self.auto_lod_file_name(source_bin_path, params, percent, algo)
            && let Ok(mut g) = known_auto_lods().lock()
        {
            g.insert(known_key(&Self::xmodel_name(source_bin_path), &name.file), cache_path.to_path_buf());
        }
    }

    /// Locates the xbin (material list) cache, `xbins\v1\<xmodelName>\<Sig(xmodel_bin)>.lz4`.
    pub fn find_xbin(&self, xmodel_bin_path: &Path) -> Option<CacheLocation> {
        let name = Self::xmodel_name(xmodel_bin_path);
        let dir = self.dirs.ape_xbin.join(&name);
        let mut expected = None;
        if xmodel_bin_path.is_file()
            && let Some(hash) = self.backend.xbin_key(xmodel_bin_path)
        {
            let file = format!("{hash}.lz4");
            expected = Some(hash);
            let exact = dir.join(&file);
            if self.policy.use_ape_cache && exact.is_file() {
                return Some(CacheLocation::new(exact, CacheMatch::Exact, expected, CacheOrigin::Ape));
            }
            let label = format!("{} (materials)", file_name_of(xmodel_bin_path));
            let job = Some(ConvertJob::XBin { bin: xmodel_bin_path });
            if let Some(c) = self.apex_entry(&self.dirs.apex_xbin.join(&name).join(&file), &label, job, expected.clone()) {
                return Some(c);
            }
        }
        let ape = if self.policy.use_ape_cache { newest(&dir, "*.lz4", expected.clone()) } else { None };
        ape.or_else(|| self.stock_xbin.as_ref().and_then(|s| newest(&s.join(&name), "*.lz4", expected.clone())))
    }

    /// Locates an xanim cache converted for one model,
    /// `xanims\v11\<anim>\<anim>_<animHash>_<model>_<Sig(model xmodel_bin)>.lz4`, converting it into Apex's cache when
    /// neither cache has it. `query` is `None` when the anim or model source is not on disk (then only the newest APE
    /// file by name can answer, from `anim_name` and `model_name`).
    pub fn find_xanim(&self, anim_name: &str, model_name: &str, query: Option<&XAnimQuery<'_>>) -> Option<CacheLocation> {
        let dir = self.dirs.ape_xanim.join(anim_name);
        let mut expected = None;
        if let Some(q) = query.filter(|q| q.anim_bin.is_file() && q.model_bin.is_file())
            && let Some(keyed) = self.backend.xanim_file(q)
        {
            expected = Some(keyed.hash.clone());
            let exact = dir.join(&keyed.file);
            if self.policy.use_ape_cache && exact.is_file() {
                return Some(CacheLocation::new(exact, CacheMatch::Exact, expected, CacheOrigin::Ape));
            }
            let label = format!("{anim_name} on {model_name}");
            let dest = self.dirs.apex_xanim.join(anim_name).join(&keyed.file);
            if let Some(c) = self.apex_entry(&dest, &label, Some(ConvertJob::XAnim(q)), expected.clone()) {
                return Some(c);
            }
        }
        if self.policy.use_ape_cache { newest(&dir, &format!("{anim_name}_*_{model_name}_*.lz4"), expected) } else { None }
    }

    /// Apex's cache entry, converting when allowed; `None` when unavailable or the conversion failed.
    fn apex_entry(&self, path: &Path, label: &str, job: Option<ConvertJob<'_, B::Params>>, expected: Option<String>) -> Option<CacheLocation> {
        if self.policy.use_apex_cache && longer_than_header(path) {
            return Some(CacheLocation::new(path.to_path_buf(), CacheMatch::Exact, expected, CacheOrigin::ApexCache));
        }
        if !self.policy.convert_missing {
            return None;
        }
        let job = job?;
        let c = self.backend.convert(&job, path, label, !self.policy.use_apex_cache).ok()?;
        Some(CacheLocation { path: c.path, match_kind: CacheMatch::Exact, expected_hash: expected, origin: c.origin, payload: c.payload })
    }
}

fn file_name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A file with more than a header's 4 bytes: header-only files are interrupted writes.
fn longer_than_header(p: &Path) -> bool {
    fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 4)
}

type Known = Mutex<HashMap<String, PathBuf>>;

/// xmodel folder\expected file name -> where Dragon actually wrote that LOD (this process).
fn known_auto_lods() -> &'static Known {
    static KNOWN: OnceLock<Known> = OnceLock::new();
    KNOWN.get_or_init(|| Mutex::new(HashMap::new()))
}

fn known_key(folder: &str, file: &str) -> String {
    fold_key(&format!("{folder}\\{file}")).into_owned()
}

/// The newest `pattern` file of `dir` that is more than a header and, for `pct*` patterns, not another decimator's
/// (`pct25_lodh1_...` is an auto LOD from `find_autogen_xmesh`: never a stand-in for APE's).
fn newest(dir: &Path, pattern: &str, expected: Option<String>) -> Option<CacheLocation> {
    let rd = fs::read_dir(dir).ok()?;
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !glob_match(pattern, &name) {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() || meta.len() <= 4 {
            continue;
        }
        if pattern.starts_with("pct") && name.to_ascii_lowercase().contains("_lod") {
            continue;
        }
        let t = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(bt, _)| t > *bt) {
            best = Some((t, e.path()));
        }
    }
    best.map(|(_, p)| CacheLocation::new(p, CacheMatch::ByName, expected, CacheOrigin::Ape))
}

/// `*` matches any run of characters; everything else matches itself, ignoring ASCII case.
fn glob_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let n: Vec<char> = name.to_ascii_lowercase().chars().collect();
    let (mut pi, mut ni) = (0usize, 0usize);
    let (mut star, mut mark) = (None, 0usize);
    while ni < n.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if pi < p.len() && p[pi] == n[ni] {
            pi += 1;
            ni += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// `Path.GetFullPath(Path.Combine(root, value))` for a GDT file value, written lexically: surrounding quotes and
/// doubled separators go, `/` becomes `\`, a rooted value is returned as it is.
pub fn resolve_under(root: &Path, value: &str) -> PathBuf {
    let mut v = value.trim().trim_matches('"').replace("\\\\", "\\").replace('/', "\\");
    while v.contains("\\\\") {
        v = v.replace("\\\\", "\\");
    }
    let b = v.as_bytes();
    let rooted = b.first() == Some(&b'\\') || b.get(1) == Some(&b':');
    if rooted {
        return PathBuf::from(v);
    }
    let combined = format!("{}\\{}", root.to_string_lossy().trim_end_matches(['\\', '/']), v.trim_start_matches('\\'));
    PathBuf::from(normalize(&combined))
}

/// Lexical `GetFullPath` for an absolute path: separators unified, `.` dropped, `..` popped (never above the root).
fn normalize(path: &str) -> String {
    let p = path.replace('/', "\\");
    let (prefix, rest) = match p.find(':') {
        Some(1) => (p[..2].to_string(), &p[2..]),
        _ => (String::new(), p.as_str()),
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in rest.split('\\') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    format!("{prefix}\\{}", parts.join("\\"))
}
