//! Apex's own ToolsGfx cache and the policy for which caches a lookup may use (C# `ApexToolsGfxCache`, `CachePolicy`,
//! `ConversionScope`; AP-RND-29, AP-DATA-53, AP-DATA-54).
//!
//! Apex's cache has APE's layout, file names and container (`xmeshes\v39`, `xbins\v1`, `images\v20`, `xanims\v11`,
//! `shaders_modtools\v14\f8`), so one reader serves both. Names are content hashes of the sources, so one cache
//! serves any install. Nothing is ever written into the game install: every write here goes under the root this was
//! built with, which [`ApexToolsGfxCache::from_system`] takes from `%LOCALAPPDATA%\Apex\ToolsGfxCache`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use crate::hashing::Signatures;
use crate::io::{DataError, DataResult, lz4_write_file};

/// `xmeshes\v39`.
pub const XMESH_CACHE_VERSION: u32 = 39;
/// `xbins\v1`.
pub const XBIN_CACHE_VERSION: u32 = 1;
/// `images\v20`.
pub const IMAGE_CACHE_VERSION: u32 = 20;
/// `xanims\v11`.
pub const XANIM_CACHE_VERSION: u32 = 11;
/// `shaders_modtools\v14`.
pub const SHADER_CACHE_VERSION: u32 = 14;
/// `shaders_modtools\v14\f8`.
pub const SHADER_CACHE_FLAGS: u32 = 8;

/// Which caches a lookup may use. The order is always APE's cache (exact hash), then Apex's, then converting the
/// source now (for shaders, compiling it), then APE's newest file by name (stale).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CachePolicy {
    pub use_ape_cache: bool,
    pub use_apex_cache: bool,
    pub convert_missing: bool,
}

impl Default for CachePolicy {
    fn default() -> Self {
        CachePolicy { use_ape_cache: true, use_apex_cache: true, convert_missing: true }
    }
}

impl CachePolicy {
    /// The policy an `APEX_TOOLSGFX_CACHE` value asks for (trimmed, any case): `apex-only` ignores APE's cache,
    /// `ape-only` never converts, `no-apex-cache` always re-converts (still writing the result); anything else is the
    /// default.
    pub fn from_env_value(value: Option<&str>) -> Self {
        let d = CachePolicy::default();
        match value.map(|v| v.trim().to_lowercase()).as_deref() {
            Some("apex-only") => CachePolicy { use_ape_cache: false, ..d },
            Some("ape-only") => CachePolicy { use_apex_cache: false, convert_missing: false, ..d },
            Some("no-apex-cache") => CachePolicy { use_apex_cache: false, ..d },
            _ => d,
        }
    }

    /// The policy from this process's `APEX_TOOLSGFX_CACHE`.
    pub fn from_system() -> Self {
        Self::from_env_value(std::env::var("APEX_TOOLSGFX_CACHE").ok().as_deref())
    }
}

/// Where a cache file came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheOrigin {
    /// APE's own cache under the install's `share\assetconvert\ToolsGfx` (read only).
    Ape,
    /// Apex's cache, converted in an earlier session (or by another thread this one waited for).
    ApexCache,
    /// Converted by this call, and written to Apex's cache.
    ApexConverted,
}

/// One resolution Apex did: a hit in its cache, a conversion, or a failed conversion.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversionEvent {
    /// What was resolved (e.g. the xmodel_bin file name).
    pub asset: String,
    /// The Apex cache file.
    pub path: PathBuf,
    /// [`CacheOrigin::ApexCache`] or [`CacheOrigin::ApexConverted`].
    pub origin: CacheOrigin,
    /// Conversion time (0 for hits).
    pub milliseconds: f64,
    /// Why the conversion failed.
    pub error: Option<String>,
}

/// The events of one load, so its caller can say whether what it loaded came from Apex's converter (C#
/// `ConversionScope`, passed explicitly instead of flowing through an async-local).
#[derive(Debug, Default)]
pub struct ConversionLog {
    events: Mutex<Vec<ConversionEvent>>,
}

impl ConversionLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&self, e: ConversionEvent) {
        if let Ok(mut v) = self.events.lock() {
            v.push(e);
        }
    }

    /// A snapshot of the events so far.
    pub fn events(&self) -> Vec<ConversionEvent> {
        self.events.lock().map(|v| v.clone()).unwrap_or_default()
    }

    /// True when anything loaded came from Apex's converter or cache.
    pub fn any_from_apex(&self) -> bool {
        self.events().iter().any(|e| e.error.is_none())
    }

    /// For a status line: "converted by Apex (3 files, 120 ms)", "converted by Apex (cached, 2 files)", or `None` when
    /// nothing came from Apex.
    pub fn summary(&self) -> Option<String> {
        let ok: Vec<ConversionEvent> = self.events().into_iter().filter(|e| e.error.is_none()).collect();
        if ok.is_empty() {
            return None;
        }
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let converted: Vec<&ConversionEvent> = ok.iter().filter(|e| e.origin == CacheOrigin::ApexConverted).collect();
        if !converted.is_empty() {
            let ms: f64 = converted.iter().map(|e| e.milliseconds).sum();
            return Some(format!("converted by Apex ({} file{}, {ms:.0} ms)", converted.len(), plural(converted.len())));
        }
        Some(format!("converted by Apex (cached, {} file{})", ok.len(), plural(ok.len())))
    }
}

/// What [`ApexToolsGfxCache::get_or_convert`] resolved.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub path: PathBuf,
    pub origin: CacheOrigin,
    /// The payload just written, when this call (or one it waited for) converted it, so the caller can parse it
    /// instead of reading the file back; `None` when the file was already there.
    pub payload: Option<Arc<Vec<u8>>>,
}

/// The outcome of one conversion: the payload when it was converted or found (`None`: a finished one found on disk).
type InFlight = Arc<OnceLock<Result<Option<Arc<Vec<u8>>>, String>>>;

/// Apex's ToolsGfx cache under one root (C# `ApexToolsGfxCache`). Share one per process; it is `Sync`.
#[derive(Debug)]
pub struct ApexToolsGfxCache {
    root: PathBuf,
    signatures: Signatures,
    in_flight: Mutex<HashMap<String, InFlight>>,
}

impl ApexToolsGfxCache {
    /// A cache rooted at `root` (made absolute), keeping its file signatures in `<root>\filesignatures.tsv`.
    pub fn new(root: impl AsRef<Path>) -> Self {
        let root = std::path::absolute(root.as_ref()).unwrap_or_else(|_| root.as_ref().to_path_buf());
        let signatures = Signatures::persistent(root.join("filesignatures.tsv"));
        ApexToolsGfxCache { root, signatures, in_flight: Mutex::new(HashMap::new()) }
    }

    /// The default root: `APEX_TOOLSGFX_CACHE_DIR` when set, else `%LOCALAPPDATA%\Apex\ToolsGfxCache`.
    pub fn default_root(cache_dir_env: Option<&str>, local_app_data: Option<&Path>) -> Option<PathBuf> {
        Self::default_root_named(cache_dir_env, local_app_data, if cfg!(debug_assertions) { "Apex-dev" } else { "Apex" })
    }

    /// [`ApexToolsGfxCache::default_root`] with the default folder named `app_folder` (`Apex`, or `Apex-dev` in any
    /// build with debug assertions, so a development run never fills the real cache).
    pub fn default_root_named(cache_dir_env: Option<&str>, local_app_data: Option<&Path>, app_folder: &str) -> Option<PathBuf> {
        match cache_dir_env.filter(|d| !d.is_empty()) {
            Some(dir) => Some(PathBuf::from(dir)),
            None => local_app_data.map(|l| l.join(app_folder).join("ToolsGfxCache")),
        }
    }

    /// The cache at this machine's default root ([`ApexToolsGfxCache::default_root`] over the process environment).
    pub fn from_system() -> Option<Self> {
        let env = std::env::var("APEX_TOOLSGFX_CACHE_DIR").ok();
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        Self::default_root(env.as_deref(), local.as_deref()).map(Self::new)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The file-signature memo for this cache.
    pub fn signatures(&self) -> &Signatures {
        &self.signatures
    }

    pub fn xmesh_dir(&self) -> PathBuf {
        self.root.join("xmeshes").join(format!("v{XMESH_CACHE_VERSION}"))
    }

    pub fn xbin_dir(&self) -> PathBuf {
        self.root.join("xbins").join(format!("v{XBIN_CACHE_VERSION}"))
    }

    pub fn image_dir(&self) -> PathBuf {
        self.root.join("images").join(format!("v{IMAGE_CACHE_VERSION}"))
    }

    pub fn xanim_dir(&self) -> PathBuf {
        self.root.join("xanims").join(format!("v{XANIM_CACHE_VERSION}"))
    }

    /// Shader variants Apex compiled from `shaders_stable_toolsgfx`: APE's `_deps` + blob layout.
    pub fn shader_dir(&self) -> PathBuf {
        self.root.join("shaders_modtools").join(format!("v{SHADER_CACHE_VERSION}")).join(format!("f{SHADER_CACHE_FLAGS:x}"))
    }

    /// `path` if it is a cache file (unless `reconvert`), else runs `convert` (once per path even when several threads
    /// ask at once; the others wait and share the result) and writes its payload there atomically. Each call is
    /// recorded in `log`. A failed conversion writes nothing; every caller waiting on it gets its error.
    pub fn get_or_convert(
        &self,
        path: &Path,
        label: &str,
        convert: impl FnOnce() -> DataResult<Vec<u8>>,
        reconvert: bool,
        log: &ConversionLog,
    ) -> DataResult<Resolved> {
        if !reconvert && is_cache_file(path) {
            record_hit(log, label, path);
            return Ok(Resolved { path: path.into(), origin: CacheOrigin::ApexCache, payload: None });
        }
        let key = path.to_string_lossy().to_lowercase();
        let cell: InFlight = match self.in_flight.lock() {
            Ok(mut m) => m.entry(key.clone()).or_default().clone(),
            Err(_) => Arc::default(),
        };
        let mut ran = false;
        let mut own_error = None;
        let result = cell.get_or_init(|| {
            // The check above and taking the cell are not one step: a conversion that finished in between has
            // written the file, and running it again would convert the same source twice.
            if !reconvert && is_cache_file(path) {
                record_hit(log, label, path);
                return Ok(None);
            }
            ran = true;
            let start = Instant::now();
            let outcome = convert().and_then(|bytes| lz4_write_file(path, &bytes).map(|()| bytes));
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            let (error, value) = match outcome {
                Ok(bytes) => (None, Ok(Some(Arc::new(bytes)))),
                Err(e) => {
                    let msg = e.to_string();
                    own_error = Some(e);
                    (Some(msg.clone()), Err(msg))
                }
            };
            log.record(ConversionEvent {
                asset: label.into(),
                path: path.into(),
                origin: CacheOrigin::ApexConverted,
                milliseconds: ms,
                error,
            });
            value
        });
        let result = result.clone();
        if let Ok(mut m) = self.in_flight.lock()
            && m.get(&key).is_some_and(|c| Arc::ptr_eq(c, &cell))
        {
            m.remove(&key);
        }
        match (result, own_error) {
            (Ok(Some(bytes)), _) => Ok(Resolved {
                path: path.into(),
                origin: if ran { CacheOrigin::ApexConverted } else { CacheOrigin::ApexCache },
                payload: Some(bytes),
            }),
            (Ok(None), _) => Ok(Resolved { path: path.into(), origin: CacheOrigin::ApexCache, payload: None }),
            (Err(_), Some(e)) => Err(e),
            (Err(msg), None) => Err(DataError::Invalid(msg)),
        }
    }
}

/// A cache file that counts as there: a file of more than 4 bytes (a shorter one is a stub, AP-DATA-54).
pub fn is_cache_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 4)
}

fn record_hit(log: &ConversionLog, label: &str, path: &Path) {
    log.record(ConversionEvent { asset: label.into(), path: path.into(), origin: CacheOrigin::ApexCache, milliseconds: 0.0, error: None });

}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn ap_rnd_29_policy_from_env_value() {
        let d = CachePolicy::default();
        assert_eq!(CachePolicy::from_env_value(None), d);
        assert!(!CachePolicy::from_env_value(Some(" APEX-ONLY ")).use_ape_cache);
        let ape = CachePolicy::from_env_value(Some("ape-only"));
        assert!(!ape.use_apex_cache && !ape.convert_missing && ape.use_ape_cache);
        let none = CachePolicy::from_env_value(Some("no-apex-cache"));
        assert!(!none.use_apex_cache && none.convert_missing);
        assert_eq!(CachePolicy::from_env_value(Some("bogus")), d);
    }

    #[test]
    fn ap_data_53_default_root() {
        let local = Path::new("C:\\Users\\u\\AppData\\Local");
        assert_eq!(
            ApexToolsGfxCache::default_root_named(None, Some(local), "Apex"),
            Some(local.join("Apex").join("ToolsGfxCache"))
        );
        assert_eq!(
            ApexToolsGfxCache::default_root_named(None, Some(local), "Apex-dev"),
            Some(local.join("Apex-dev").join("ToolsGfxCache"))
        );
        assert_eq!(ApexToolsGfxCache::default_root(None, Some(local)), ApexToolsGfxCache::default_root_named(None, Some(local), "Apex-dev"));
        assert_eq!(ApexToolsGfxCache::default_root_named(Some("D:\\c"), Some(local), "Apex"), Some(PathBuf::from("D:\\c")));
        assert_eq!(ApexToolsGfxCache::default_root(Some("D:\\c"), Some(local)), Some(PathBuf::from("D:\\c")));
        assert_eq!(ApexToolsGfxCache::default_root(Some(""), None), None);
    }

    #[test]
    fn ap_data_54_get_or_convert_once_then_cached() -> DataResult<()> {
        let dir = tempfile::tempdir().map_err(|e| DataError::io("tempdir", e))?;
        let cache = ApexToolsGfxCache::new(dir.path());
        assert!(cache.xmesh_dir().ends_with("xmeshes\\v39") || cache.xmesh_dir().ends_with("xmeshes/v39"));
        let target = cache.xbin_dir().join("m").join("x.lz4");
        let runs = AtomicUsize::new(0);
        let log = ConversionLog::new();
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    start.wait();
                    let r = cache.get_or_convert(
                        &target,
                        "m.xmodel_bin",
                        || {
                            runs.fetch_add(1, Ordering::SeqCst);
                            Ok(vec![1, 2, 3])
                        },
                        false,
                        &log,
                    );
                    assert!(r.is_ok());
                });
            }
        });
        assert_eq!(runs.load(Ordering::SeqCst), 1, "eight threads asking at once convert once");
        assert_eq!(crate::io::lz4_read_file(&target)?, vec![1, 2, 3]);
        let again = cache.get_or_convert(&target, "m", || Ok(vec![9]), false, &log)?;
        assert_eq!((again.origin, again.payload.is_none()), (CacheOrigin::ApexCache, true));
        assert!(log.summary().is_some_and(|s| s.starts_with("converted by Apex (")));
        // A failed conversion writes nothing and says why.
        let bad = cache.xbin_dir().join("bad.lz4");
        let err = cache.get_or_convert(&bad, "bad", || Err(DataError::Invalid("no surfaces".into())), false, &log);
        assert!(err.is_err() && !bad.exists());
        assert!(log.events().iter().any(|e| e.error.as_deref() == Some("no surfaces")));
        Ok(())
    }

    #[test]
    fn ap_data_54_a_file_of_four_bytes_or_less_is_not_a_hit() -> DataResult<()> {
        let dir = tempfile::tempdir().map_err(|e| DataError::io("tempdir", e))?;
        let cache = ApexToolsGfxCache::new(dir.path());
        let target = cache.image_dir().join("Texture_color_mipAvg").join("a_0_x.lz4");
        std::fs::create_dir_all(target.parent().unwrap()).map_err(|e| DataError::io("mkdir", e))?;
        std::fs::write(&target, [1u8, 2, 3, 4]).map_err(|e| DataError::io(&target, e))?;
        let log = ConversionLog::new();
        let converted = cache.get_or_convert(&target, "a", || Ok(vec![9; 5]), false, &log)?;
        assert_eq!(converted.origin, CacheOrigin::ApexConverted);
        assert_eq!(crate::io::lz4_read_file(&target)?, vec![9; 5]);
        // Now the file is more than four bytes: a hit.
        let hit = cache.get_or_convert(&target, "a", || Ok(vec![0]), false, &log)?;
        assert_eq!((hit.origin, hit.payload.is_none()), (CacheOrigin::ApexCache, true));
        Ok(())
    }

    #[test]
    fn ap_data_54_summary_wording() {
        let log = ConversionLog::new();
        assert_eq!(log.summary(), None);
        let ev = |origin, ms| ConversionEvent { asset: "a".into(), path: "p".into(), origin, milliseconds: ms, error: None };
        log.record(ev(CacheOrigin::ApexCache, 0.0));
        assert_eq!(log.summary().as_deref(), Some("converted by Apex (cached, 1 file)"));
        log.record(ev(CacheOrigin::ApexConverted, 60.4));
        log.record(ev(CacheOrigin::ApexConverted, 59.8));
        assert_eq!(log.summary().as_deref(), Some("converted by Apex (2 files, 120 ms)"));
    }
}
