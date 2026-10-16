//! The real cache pipeline behind `ModelCacheLocator`: the cache keys of `hashing` and the converters of `conversion`,
//! writing into Apex's own cache (`ApexToolsGfxCache`). Nothing is ever written into the install.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::model_locator::{CacheDirs, ConvertJob, Converted, KeyedFile, LocatorBackend, XAnimQuery};
use crate::conversion::xanim::{self, XAnimSettings};
use crate::conversion::xmodel;
use crate::conversion::{ApexToolsGfxCache, ConversionLog};
use crate::hashing::{AutoLodAlgo, XModelLodParameters, xanim_hash, xmesh_hash};

/// Keys from `hashing`, conversion by `conversion`.
pub struct ToolsGfxBackend {
    apex: Arc<ApexToolsGfxCache>,
    log: ConversionLog,
}

impl ToolsGfxBackend {
    /// `apex` is Apex's cache (shared by the process); conversions are recorded in `log`.
    pub fn new(apex: Arc<ApexToolsGfxCache>, log: ConversionLog) -> ToolsGfxBackend {
        ToolsGfxBackend { apex, log }
    }

    /// What this backend converted or found (`ConversionLog::summary` is the "converted by Apex (3 files)" note).
    pub fn log(&self) -> &ConversionLog {
        &self.log
    }

    fn signature(&self, path: &Path) -> Option<crate::hashing::CacheHash> {
        self.apex.signatures().file_signature(path).ok()
    }
}

impl CacheDirs {
    /// The folders of an install (`share\assetconvert\ToolsGfx`, `model_export`, `xanim_export`) and of Apex's cache.
    pub fn for_install(install_root: &Path, apex: &ApexToolsGfxCache) -> CacheDirs {
        let tools: PathBuf = install_root.join("share").join("assetconvert").join("ToolsGfx");
        CacheDirs {
            ape_xmesh: tools.join("xmeshes").join(format!("v{}", crate::conversion::XMESH_CACHE_VERSION)),
            ape_xbin: tools.join("xbins").join(format!("v{}", crate::conversion::XBIN_CACHE_VERSION)),
            ape_xanim: tools.join("xanims").join(format!("v{}", crate::conversion::XANIM_CACHE_VERSION)),
            apex_xmesh: apex.xmesh_dir(),
            apex_xbin: apex.xbin_dir(),
            apex_xanim: apex.xanim_dir(),
            model_export: install_root.join("model_export"),
            xanim_export: install_root.join("xanim_export"),
        }
    }
}

impl LocatorBackend for ToolsGfxBackend {
    type Params = XModelLodParameters;
    type Algo = AutoLodAlgo;

    fn xmesh_key(&self, bin: &Path, params: &XModelLodParameters, autogen_source: Option<&str>) -> Option<String> {
        let sig = self.signature(bin)?;
        // APE hashes the LOD0 path string and, when that file exists, its signature; otherwise the zero hash.
        let auto = autogen_source.map(|p| (p, self.signature(Path::new(p)).unwrap_or_default()));
        Some(xmesh_hash(sig, *params, auto, None).to_file_name())
    }

    fn auto_lod_key(&self, source_bin: &Path, params: &XModelLodParameters, algo: &AutoLodAlgo) -> Option<String> {
        Some(xmesh_hash(self.signature(source_bin)?, *params, None, Some(algo)).to_file_name())
    }

    fn algo_marker(&self, algo: &AutoLodAlgo) -> String {
        algo.marker()
    }

    fn xbin_key(&self, bin: &Path) -> Option<String> {
        Some(self.signature(bin)?.to_file_name())
    }

    fn xanim_file(&self, q: &XAnimQuery<'_>) -> Option<KeyedFile> {
        let anim_hash = xanim_hash(self.signature(q.anim_bin)?, q.type_, q.looping, q.use_bones, q.node);
        let model_hash = self.signature(q.model_bin)?;
        Some(KeyedFile { file: xanim::cache_file_name(q.anim_name, anim_hash, q.model_name, model_hash), hash: anim_hash.to_file_name() })
    }

    fn convert(&self, job: &ConvertJob<'_, XModelLodParameters>, dest: &Path, label: &str, reconvert: bool) -> Result<Converted, String> {
        let convert = || match job {
            ConvertJob::XMesh { bin, params, percent, autogen_source } => xmodel::convert_xmesh(bin, **params, *percent, autogen_source.map(Path::new)),
            ConvertJob::XBin { bin } => xmodel::convert_xbin(bin),
            ConvertJob::XAnim(q) => xanim::convert_files(
                q.anim_bin,
                q.model_bin,
                &XAnimSettings { kind: q.type_.to_string(), looping: q.looping, use_bones: q.use_bones, node: q.node.to_string() },
            ),
        };
        let resolved = self.apex.get_or_convert(dest, label, convert, reconvert, &self.log).map_err(|e| e.to_string())?;
        Ok(Converted { path: resolved.path, origin: resolved.origin, payload: resolved.payload.map(|p| (*p).clone()) })
    }
}
