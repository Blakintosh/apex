//! The ToolsGfx data of one install, bundled for the renderer (C# `ToolsGfxData`, `ToolsGfxInstall`): the shader cache
//! (with `D3DCompile` for custom sources), techsetdefs, the image cache with APE's conversion behind it, the model
//! caches, a GDT lookup and the material deffile's defaults. Thread-safe; everything caches what it loads.
//!
//! Nothing is ever written into the install: conversions and compiles go to Apex's own cache, whose root the caller
//! gives (tests pass a temporary folder).

mod gdt_index;
mod later;
mod ispc;

pub use gdt_index::{GdtIndex, LayeredLookup, SharedLookup};
pub use ispc::IspcDll;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use anyhow::{Context as _, Result};
use ap_render_data::assets::gdt::{GdtEntry, GdtLookup};
use ap_render_data::assets::{
    BuiltinImages, CacheDirs, CachedImage, ImageCache, ImageClass, Lz4Files, ModelCacheLocator, PayloadReader, StockCache, ToolsGfxBackend,
};
use ap_render_data::conversion::images::{self as conv, ImageConversionSettings, ImageType, IspcCompressor, IspcFormat};
use ap_render_data::io::{DataError, DataResult};
use ap_render_data::conversion::{ApexToolsGfxCache, CacheOrigin, CachePolicy, ConversionLog};
use ap_render_data::hashing::Signatures;
use ap_render_data::shaders::{ShaderCache, ShaderCachePaths, ShaderCachePolicy};
use ap_render_data::techsets::{EvaluatedTexture, TechsetdefLibrary};

use crate::shaders::D3DCompiler;

/// Where an install keeps what the preview reads.
#[derive(Clone, Debug)]
pub struct InstallPaths {
    pub root: PathBuf,
    pub shader_cache: PathBuf,
    pub image_cache: PathBuf,
    pub techsetdefs: PathBuf,
    pub shader_sources: PathBuf,
    pub model_export: PathBuf,
    pub xanim_export: PathBuf,
    pub texture_assets: PathBuf,
}

impl InstallPaths {
    pub fn new(root: &Path) -> InstallPaths {
        let tools = root.join("share").join("assetconvert").join("ToolsGfx");
        InstallPaths {
            root: root.to_path_buf(),
            shader_cache: tools.join("shaders_modtools").join("v14").join("f8"),
            image_cache: tools.join("images").join("v20"),
            techsetdefs: root.join("share").join("raw").join("techsetdefs_stable_toolsgfx"),
            shader_sources: root.join("share").join("raw").join("shaders_stable_toolsgfx"),
            model_export: root.join("model_export"),
            xanim_export: root.join("xanim_export"),
            texture_assets: root.join("texture_assets"),
        }
    }

    /// The shader cache and the techsetdefs both exist (AP-DATA-02).
    pub fn is_available(&self) -> bool {
        self.shader_cache.is_dir() && self.techsetdefs.is_dir()
    }
}

/// How to open an install's data.
pub struct DataOptions {
    /// Apex's own cache (conversions, compiles). `None`: [`ApexToolsGfxCache::from_system`].
    pub apex_cache_root: Option<PathBuf>,
    pub policy: CachePolicy,
    /// Asset lookups tried before the install's own GDTs (the editor's records, so unsaved edits preview).
    pub lookup: Option<Box<dyn SharedLookup>>,
    pub stock_root: Option<PathBuf>,
    /// An image that has to be converted is first given uncompressed (`convert_face_provisional`), and converted for
    /// the cache on a background thread: a host that shows the result (the editor's preview) doesn't wait for the
    /// block encoder. Off by default: a caller then gets exactly what the cache will hold.
    pub provisional_images: bool,
}

impl Default for DataOptions {
    fn default() -> Self {
        DataOptions { apex_cache_root: None, policy: CachePolicy::from_system(), lookup: None, stock_root: None, provisional_images: false }
    }
}

/// An image a texture element names, loaded (or why not).
#[derive(Clone)]
pub struct ResolvedImage {
    pub image: Option<Arc<CachedImage>>,
    pub source: Option<PathBuf>,
    pub error: Option<String>,
    /// APE couldn't load it either (no GDT entry, no source to convert): APE then fails the material.
    pub missing: bool,
    /// The image needed the install's converter and the converter can't run (`error` gives why, as "Apex can't convert
    /// images: ..."). That message names no image: it is one problem for the install, not one per image.
    pub converter_blocked: bool,
    pub origin: CacheOrigin,
}

impl ResolvedImage {
    fn failed(source: Option<PathBuf>, error: String, missing: bool) -> ResolvedImage {
        ResolvedImage { image: None, source, error: Some(error), missing, converter_blocked: false, origin: CacheOrigin::Ape }
    }

    fn converter_blocked(source: Option<PathBuf>, reason: &str) -> ResolvedImage {
        ResolvedImage { converter_blocked: true, ..ResolvedImage::failed(source, format!("Apex can't convert images: {reason}"), false) }
    }
}

type LoadedImages = HashMap<String, (String, Weak<CachedImage>)>;
/// A face's cache file, where it came from, and its payload when just converted.
type FaceFile = (PathBuf, CacheOrigin, Option<Arc<Vec<u8>>>);

pub struct RenderData {
    pub install: InstallPaths,
    pub policy: CachePolicy,
    pub apex_cache: Arc<ApexToolsGfxCache>,
    pub shaders: Arc<ShaderCache>,
    pub images: ImageCache,
    pub models: ModelCacheLocator<ToolsGfxBackend>,
    pub stock: Option<StockCache>,
    pub gdt: LayeredLookup,
    extras: GdtIndex,
    techsets: OnceLock<std::result::Result<TechsetdefLibrary, String>>,
    material_defaults: OnceLock<HashMap<String, String>>,
    /// The install's converter, or why it can't be used (shared with the background conversions).
    ispc: Arc<OnceLock<Result<IspcDll, String>>>,
    loaded: Mutex<LoadedImages>,
    /// Images converted behind a provisional one (`DataOptions::provisional_images`); `None` when that is off.
    later: Option<later::Later>,
}

impl RenderData {
    pub fn open(root: &Path, options: DataOptions) -> Result<RenderData> {
        let install = InstallPaths::new(root);
        // EXR sources are read by the install's OpenEXR DLL (C# `NativeLibs.GetExr`).
        conv::set_install_root(root);
        let apex_cache = Arc::new(match options.apex_cache_root {
            Some(r) => ApexToolsGfxCache::new(r),
            None => ApexToolsGfxCache::from_system().context("no LOCALAPPDATA for Apex's cache")?,
        });
        let policy = options.policy;
        let shader_policy = ShaderCachePolicy { use_ape_cache: policy.use_ape_cache, use_apex_cache: policy.use_apex_cache, compile_missing: policy.convert_missing };
        let shaders = Arc::new(ShaderCache::new(ShaderCachePaths::for_install(root, apex_cache.root()), shader_policy, Some(Arc::new(D3DCompiler))));
        let stock = options.stock_root.as_deref().map(StockCache::new);
        let images = ImageCache::new(
            install.image_cache.clone(),
            install.texture_assets.clone(),
            stock.iter().map(|s| s.image_cache_dir().to_path_buf()).collect(),
            Arc::new(Signatures::in_memory()),
        );
        let models = ModelCacheLocator::new(
            CacheDirs::for_install(root, &apex_cache),
            ToolsGfxBackend::new(apex_cache.clone(), ConversionLog::new()),
            policy,
            stock.as_ref(),
        );
        let ispc: Arc<OnceLock<Result<IspcDll, String>>> = Arc::default();
        let later = options.provisional_images.then(|| later::Later::new(apex_cache.clone(), ispc.clone(), install.root.clone()));
        let extras = GdtIndex::for_install_extras(root);
        let mut layers: Vec<Box<dyn SharedLookup>> = Vec::new();
        layers.push(options.lookup.unwrap_or_else(|| Box::new(GdtIndex::for_install(root))));
        layers.push(Box::new(extras.clone()));
        if let Some(s) = &stock {
            layers.push(Box::new(StockManifests(s.manifest_dir().to_path_buf(), OnceLock::new())));
        }
        Ok(RenderData {
            install,
            policy,
            apex_cache,
            shaders,
            images,
            models,
            stock,
            gdt: LayeredLookup { layers },
            extras,
            techsets: OnceLock::new(),
            material_defaults: OnceLock::new(),
            ispc,
            later,
            loaded: Mutex::new(HashMap::new()),
        })
    }

    pub fn techsets(&self) -> Result<&TechsetdefLibrary> {
        self.techsets
            .get_or_init(|| TechsetdefLibrary::new(&self.install.techsetdefs).map_err(|e| e.to_string()))
            .as_ref()
            .map_err(|e| anyhow::anyhow!("techsetdefs: {e}"))
    }

    /// The `material` GDF's defaults (`deffiles\material.awi`): a material's GDT fields go on top of these.
    pub fn material_defaults(&self) -> &HashMap<String, String> {
        self.material_defaults.get_or_init(|| {
            let path = self.install.root.join("deffiles").join("material.awi");
            match std::fs::read(&path) {
                Ok(bytes) => ap_gdf::defaults::parse(&ap_gdf::text::decode_text(&bytes)),
                Err(_) => HashMap::new(),
            }
        })
    }

    /// The install's converter, or why it can't be used (missing, won't load, an export missing).
    /// How many images have been handed out provisionally (`DataOptions::provisional_images`) so far: something
    /// prepared while this moved holds at least one, and is not what the cache will give once it has converted.
    pub fn provisional_images_made(&self) -> u64 {
        self.later.as_ref().map_or(0, later::Later::made)
    }

    /// Waits (`limit` at most) until no image is waiting to be converted behind a provisional one or being
    /// converted; whether that came. A host that wants the cache's own images (a test, a tool that exits) asks.
    pub fn wait_for_conversions(&self, limit: std::time::Duration) -> bool {
        self.later.as_ref().is_none_or(|l| l.wait_idle(limit))
    }

    pub(crate) fn ispc(&self) -> Result<&IspcDll, &str> {
        self.ispc.get_or_init(|| IspcDll::load(&self.install.root).map_err(|e| e.to_string())).as_ref().map_err(String::as_str)
    }

    /// Invalidates the disk-backed extras GDT index and image cache folder index (call after external or saved disk
    /// GDT changes). Does no I/O on the calling thread.
    pub fn invalidate_disk(&self) {
        self.extras.invalidate();
        self.images.invalidate_index();
    }

    /// Candidate disk paths for a GDT path value (an image's `baseImage`): rooted as given, else under the root,
    /// `texture_assets` and `model_export` (AP-DATA-56).
    pub fn candidate_source_paths(&self, value: &str) -> Vec<PathBuf> {
        let mut v = value.trim().trim_matches('"').replace('/', "\\");
        while v.contains("\\\\") {
            v = v.replace("\\\\", "\\");
        }
        let v = v.trim_start_matches('\\');
        if v.is_empty() {
            return Vec::new();
        }
        let p = Path::new(v);
        if p.is_absolute() {
            return vec![p.to_path_buf()];
        }
        [&self.install.root, &self.install.texture_assets, &self.install.model_export]
            .into_iter()
            .map(|r| r.join(v))
            .collect()
    }

    /// A GDT path value (an image's `baseImage`) as an existing file: rooted as given, else under the root,
    /// `texture_assets`, `model_export` (AP-DATA-56).
    pub fn resolve_source_path(&self, value: &str) -> Option<PathBuf> {
        self.candidate_source_paths(value)
            .into_iter()
            .find(|p| p.is_file())
            .map(|p| std::path::absolute(&p).unwrap_or(p))
    }

    /// Loads the image an evaluated texture element names: built-ins through [`BuiltinImages`], image assets through
    /// their `baseImage` and the image cache (cubes from six faces), converting into Apex's cache when allowed.
    pub fn resolve_image(&self, texture: &EvaluatedTexture) -> ResolvedImage {
        let name = &texture.image_name;
        if name.is_empty() {
            return ResolvedImage::failed(None, "No image name.".into(), false);
        }
        // Built-ins the table doesn't map ($reveal, $black_gloss, …) are ordinary image assets, resolved below.
        if texture.is_builtin()
            && let Some((src, _)) = BuiltinImages::try_resolve(&self.install.texture_assets, name)
        {
            return match BuiltinImages::load(&self.images, name, Some(texture.class), &Lz4Files) {
                Ok(Some(img)) => ResolvedImage { image: Some(Arc::new(img)), source: Some(src), error: None, missing: false, converter_blocked: false, origin: CacheOrigin::Ape },
                _ => ResolvedImage::failed(Some(src), format!("Built-in image '{name}' is not mapped or not cached."), false),
            };
        }
        let Some(entry) = self.gdt.find_typed(name, "image") else {
            return ResolvedImage::failed(None, format!("Image asset '{name}' not found in the GDTs."), true);
        };
        let base_image = entry.fields.get("baseImage").cloned().unwrap_or_default();
        // Only the first comma part names the source (AP-DATA-83); the rest are options for APE's converter.
        let first = base_image.split(',').next().unwrap_or_default();
        let source = self.resolve_source_path(first);
        let class = entry.fields.get("semantic").and_then(|s| ImageClass::from_semantic(s)).unwrap_or(texture.class);
        let image_type = entry.fields.get("imageType").cloned().unwrap_or_else(|| "Texture".into());
        let is_cube = image_type.to_ascii_lowercase().starts_with("cube");
        let probe = source.clone().unwrap_or_else(|| self.install.root.join(first.replace("\\\\", "\\")));
        // Without a source file APE can't convert the image either (cube faces are resolved per face below).
        let missing = source.is_none() && !is_cube;

        // Set when an image had to be converted and the converter can't run: then a miss says so, once per install.
        let blocked = OnceLock::new();
        if (self.policy.use_ape_cache || self.policy.use_apex_cache || self.policy.convert_missing)
            && let Some(exact) = self.resolve_exact(&entry, &base_image, &blocked)
        {
            return exact;
        }
        if !self.policy.use_ape_cache {
            return ResolvedImage::failed(source, format!("Image '{name}' ({base_image}) could not be converted."), missing);
        }
        let probe_str = probe.to_string_lossy();
        if is_cube {
            return match self.images.load_cube_from_source(&probe_str, Some(class), &Lz4Files) {
                Ok(Some(img)) => ResolvedImage { image: Some(Arc::new(img)), source, error: None, missing: false, converter_blocked: false, origin: CacheOrigin::Ape },
                _ => match blocked.get() {
                    Some(reason) => ResolvedImage::converter_blocked(source, reason),
                    None => ResolvedImage::failed(source, format!("Cube image '{name}' ({base_image}) is not in the image cache."), false),
                },
            };
        }
        match self.images.find(&probe_str, Some(class), None, 0) {
            Some((hit, _)) => match self.load(std::slice::from_ref(&hit.path), &[None]) {
                Ok(img) => ResolvedImage { image: Some(img), source, error: None, missing: false, converter_blocked: false, origin: CacheOrigin::Ape },
                Err(e) => ResolvedImage::failed(source, format!("{e:#}"), false),
            },
            None => match blocked.get() {
                Some(reason) => ResolvedImage::converter_blocked(source, reason),
                None => ResolvedImage::failed(source, format!("Image '{name}' ({base_image}) is not in the image cache; open it in APE once to convert it."), missing),
            },
        }
    }

    /// The image exactly as APE would convert it: per face `<settingsDir>\<src>_<face>_<Sig(src)>` from APE's cache,
    /// else Apex's, else converted now into Apex's. `None` when the settings or a source are unusable, or conversion
    /// failed (the caller then falls back to a name-only match in APE's cache). When a face needed converting and the
    /// converter can't run, `blocked` gets its reason.
    fn resolve_exact(&self, entry: &GdtEntry, base_image: &str, blocked: &OnceLock<String>) -> Option<ResolvedImage> {
        let fields: Vec<(&String, &String)> = entry.fields.iter().collect();
        let settings = ImageConversionSettings::from_gdt(&fields).ok()?;
        let cut = base_image.split(',').next().unwrap_or_default();
        let source = self.resolve_source_path(cut)?;
        let cube = settings.image_type == ImageType::Cube;
        let faces = if cube { 6 } else { 1 };
        let resolve_face = |face: usize| -> Option<FaceFile> {
            let src = if cube { PathBuf::from(conv::cube_face_path(&source.to_string_lossy(), face)?) } else { source.clone() };
            if !src.is_file() {
                return None;
            }
            let rel = conv::cache_relative_path(self.apex_cache.signatures(), &src, &settings, face).ok()?;
            let ape = self.install.image_cache.join(&rel);
            if self.policy.use_ape_cache && std::fs::metadata(&ape).is_ok_and(|m| m.len() > 4) {
                return Some((ape, CacheOrigin::Ape, None));
            }
            let apex = self.apex_cache.image_dir().join(&rel);
            if self.policy.use_apex_cache && std::fs::metadata(&apex).is_ok_and(|m| m.len() > 4) {
                return Some((apex, CacheOrigin::ApexCache, None));
            }
            if !self.policy.convert_missing {
                return None;
            }
            // The DLL is loaded when a block format needs it, as the C# does (BC4/BC5 and uncompressed never ask).
            let ispc = LazyIspc { data: self, blocked };
            let label = format!("{} ({})", src.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(), settings.settings_directory());
            // Shown now uncompressed, converted for the cache behind (2D images; a failure here converts as before).
            if let Some(later) = self.later.as_ref().filter(|_| !cube)
                && let Ok(bytes) = conv::convert_face_provisional(&src, &settings, later::MAX_SIDE)
            {
                later.convert(later::Job { cache_file: apex.clone(), label, source: src, settings, reconvert: !self.policy.use_apex_cache });
                // A name no file has: the image is this payload until the cache file exists and is asked for.
                let mut shown = apex.into_os_string();
                shown.push(".provisional");
                return Some((PathBuf::from(shown), CacheOrigin::ApexConverted, Some(Arc::new(bytes))));
            }
            let r = self
                .apex_cache
                .get_or_convert(&apex, &label, || conv::convert_face(&src, &settings, face, &ispc), !self.policy.use_apex_cache, &ConversionLog::new())
                .ok()?;
            if r.origin == CacheOrigin::ApexConverted {
                // A new cache file: the folder index no longer matches the folders (AP-DATA-82).
                self.images.invalidate_index();
            }
            Some((r.path, r.origin, r.payload))
        };
        if self.later.as_ref().is_some_and(later::Later::take_converted) {
            // Cache files were written behind: the folder index no longer matches the folders (AP-DATA-82).
            self.images.invalidate_index();
        }
        let results: Vec<_> = if cube {
            use rayon::prelude::*;
            (0..faces).into_par_iter().map(resolve_face).collect()
        } else {
            vec![resolve_face(0)]
        };
        let mut paths = Vec::new();
        let mut payloads = Vec::new();
        let mut origin = CacheOrigin::Ape;
        // The first failing face decides, as when done one by one.
        for r in results {
            let (path, o, payload) = r?;
            if o == CacheOrigin::ApexConverted || origin == CacheOrigin::Ape {
                origin = o;
            }
            paths.push(path);
            payloads.push(payload);
        }
        let image = self.load(&paths, &payloads).ok()?;
        Some(ResolvedImage { image: Some(image), source: Some(source), error: None, missing: false, converter_blocked: false, origin })
    }

    /// One image file or six cube faces, shared with earlier callers while that image is alive and its files are
    /// unchanged. A face just converted is parsed from memory.
    fn load(&self, paths: &[PathBuf], payloads: &[Option<Arc<Vec<u8>>>]) -> Result<Arc<CachedImage>> {
        let key = paths.iter().map(|p| p.to_string_lossy().to_lowercase()).collect::<Vec<_>>().join("|");
        let stamp = paths
            .iter()
            .map(|p| match std::fs::metadata(p) {
                Ok(m) => format!("{:?}:{}", m.modified().ok(), m.len()),
                Err(_) => "-".into(),
            })
            .collect::<Vec<_>>()
            .join("|");
        if let Some((s, weak)) = self.loaded.lock().unwrap_or_else(PoisonError::into_inner).get(&key)
            && *s == stamp
            && let Some(img) = weak.upgrade()
        {
            return Ok(img);
        }
        let reader = |path: &Path| -> ap_render_data::io::DataResult<Vec<u8>> {
            match paths.iter().position(|p| p == path).and_then(|i| payloads.get(i).cloned().flatten()) {
                Some(p) => Ok((*p).clone()),
                None => Lz4Files.read_payload(path),
            }
        };
        let img = if paths.len() == 6 {
            ImageCache::load_cube(paths, &reader)?
        } else {
            ImageCache::load_file(paths.first().context("no image path")?, &reader)?
        };
        let img = Arc::new(img);
        self.loaded.lock().unwrap_or_else(PoisonError::into_inner).insert(key, (stamp, Arc::downgrade(&img)));
        Ok(img)
    }

    /// The env BRDF (t44), from the image cache.
    pub fn env_brdf(&self) -> Result<CachedImage> {
        ap_render_data::lighting::LightingStates::load_env_brdf(&self.images, &Lz4Files)?
            .context("$env_brdf_generic is not in the image cache (open any asset in APE once)")
    }
}

/// The converter as the image conversion sees it: the install's DLL, loaded on the first BC1/BC3/BC6H/BC7 level. When it
/// can't be, the reason goes to `blocked` and the level fails, so only images that need the DLL fail.
struct LazyIspc<'a> {
    data: &'a RenderData,
    blocked: &'a OnceLock<String>,
}

impl IspcCompressor for LazyIspc<'_> {
    fn compress(&self, format: IspcFormat, src: &[u8], width: usize, height: usize, bytes_per_pixel: usize, dst: &mut [u8]) -> DataResult<()> {
        match self.data.ispc() {
            Ok(dll) => dll.compress(format, src, width, height, bytes_per_pixel, dst),
            Err(reason) => {
                let _ = self.blocked.set(reason.to_owned());
                Err(DataError::Unsupported(reason.to_owned()))
            }
        }
    }
}

/// The stock caches' manifests as a lookup, made on first use.
struct StockManifests(PathBuf, OnceLock<ap_render_data::assets::StockManifestLookup>);

impl GdtLookup for StockManifests {
    fn find(&self, name: &str) -> Option<GdtEntry> {
        self.1.get_or_init(|| ap_render_data::assets::StockManifestLookup::new(self.0.clone())).find(name)
    }

    fn find_typed(&self, name: &str, type_: &str) -> Option<GdtEntry> {
        self.1.get_or_init(|| ap_render_data::assets::StockManifestLookup::new(self.0.clone())).find_typed(name, type_)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ap_render_data::assets::dxgi;
    use ap_render_data::conversion::images::ImageConversionSettings;
    use ap_render_data::io::lz4_write_file;
    use std::collections::HashMap;

    #[test]
    fn ap_data_02_install_paths_follow_the_tools_gfx_layout_and_available_needs_the_shader_cache_and_techsetdefs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paths = InstallPaths::new(root);
        let tools = root.join("share").join("assetconvert").join("ToolsGfx");
        assert_eq!(paths.root, root);
        assert_eq!(paths.shader_cache, tools.join("shaders_modtools").join("v14").join("f8"));
        assert_eq!(paths.image_cache, tools.join("images").join("v20"));
        assert_eq!(paths.techsetdefs, root.join("share").join("raw").join("techsetdefs_stable_toolsgfx"));
        assert_eq!(paths.shader_sources, root.join("share").join("raw").join("shaders_stable_toolsgfx"));
        assert_eq!(paths.model_export, root.join("model_export"));
        assert_eq!(paths.xanim_export, root.join("xanim_export"));
        assert_eq!(paths.texture_assets, root.join("texture_assets"));
        // Neither folder: not available. One of the two: still not. Both: available, whatever else is missing.
        assert!(!paths.is_available());
        std::fs::create_dir_all(&paths.shader_cache).unwrap();
        assert!(!paths.is_available(), "the shader cache alone is not enough");
        std::fs::remove_dir_all(&paths.shader_cache).unwrap();
        std::fs::create_dir_all(&paths.techsetdefs).unwrap();
        assert!(!paths.is_available(), "the techsetdefs alone are not enough");
        std::fs::create_dir_all(&paths.shader_cache).unwrap();
        assert!(paths.is_available());
        assert!(!paths.image_cache.exists(), "the image cache is not part of the rule");
        // A file where a folder should be does not count.
        let files = tempfile::tempdir().unwrap();
        let odd = InstallPaths::new(files.path());
        std::fs::create_dir_all(odd.shader_cache.parent().unwrap()).unwrap();
        std::fs::write(&odd.shader_cache, b"x").unwrap();
        std::fs::create_dir_all(&odd.techsetdefs).unwrap();
        assert!(!odd.is_available());
    }

    /// A GDT lookup over a fixed set of entries.
    struct Gdt(HashMap<String, GdtEntry>);

    impl GdtLookup for Gdt {
        fn find(&self, name: &str) -> Option<GdtEntry> {
            self.0.get(name).cloned()
        }
    }

    fn open(root: &Path, entries: Vec<GdtEntry>) -> RenderData {
        let lookup: Box<dyn SharedLookup> = Box::new(Gdt(entries.into_iter().map(|e| (e.name.clone(), e)).collect()));
        RenderData::open(
            root,
            DataOptions { apex_cache_root: Some(root.join("apex")), policy: CachePolicy::default(), lookup: Some(lookup), stock_root: None, provisional_images: false },
        )
        .unwrap()
    }

    fn put(path: &Path, bytes: &[u8]) -> PathBuf {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
        path.to_path_buf()
    }

    /// An image v20 payload: one BC7 level of 4x4 (a 16-byte block row).
    fn payload() -> Vec<u8> {
        let mut v = Vec::new();
        for x in [dxgi::BC7_UNORM, 2, 1, 4, 4, 8] {
            v.extend_from_slice(&x.to_le_bytes());
        }
        v.extend(std::iter::repeat_n(0xAB, 16));
        v
    }

    /// A 4x4 RGBA PNG: the smallest source the block formats accept.
    fn png4() -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, 4, 4);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let pixels: Vec<u8> = (0..16u8).flat_map(|i| [i * 16, 255 - i * 8, 40, 255]).collect();
        enc.write_header().unwrap().write_image_data(&pixels).unwrap();
        out
    }

    fn image_asset_with(name: &str, base_image: &str, extra: &[(&str, &str)]) -> GdtEntry {
        let mut e = image_asset(name, base_image);
        e.fields.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        e
    }

    fn image_asset(name: &str, base_image: &str) -> GdtEntry {
        let fields = HashMap::from([("baseImage".to_string(), base_image.to_string())]);
        GdtEntry { name: name.into(), gdf: Some("image.gdf".into()), parent: None, fields, source_file: "test.gdt".into() }
    }

    fn texture(image: &str) -> EvaluatedTexture {
        EvaluatedTexture {
            name: "colorMap".into(),
            image_name: image.into(),
            is_default: false,
            class: ImageClass::Color,
            allowed_classes: vec![ImageClass::Color],
        }
    }

    #[test]
    fn ap_data_56_a_gdt_path_resolves_rooted_then_root_then_texture_assets_then_model_export() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let data = open(root, Vec::new());
        let at = |rel: &str| root.join(rel);
        put(&at("texture_assets\\t\\a.tif"), b"x");
        put(&at("model_export\\m.tif"), b"x");
        put(&at("shared.tif"), b"x");
        put(&at("texture_assets\\shared.tif"), b"x");
        put(&at("model_export\\shared.tif"), b"x");
        // Texture assets come before model_export, and the root before both.
        assert_eq!(data.resolve_source_path("t\\a.tif"), Some(at("texture_assets\\t\\a.tif")));
        assert_eq!(data.resolve_source_path("m.tif"), Some(at("model_export\\m.tif")));
        assert_eq!(data.resolve_source_path("shared.tif"), Some(at("shared.tif")));
        // A rooted value is used as it is when the file is there, and not when it is not.
        let rooted = at("texture_assets\\t\\a.tif");
        assert_eq!(data.resolve_source_path(&rooted.to_string_lossy()), Some(rooted.clone()));
        assert_eq!(data.resolve_source_path(&at("nope\\x.tif").to_string_lossy()), None);
        // Quotes, forward slashes, doubled and leading separators are normalised first.
        assert_eq!(data.resolve_source_path("  \"\\\\t/a.tif\"  "), Some(at("texture_assets\\t\\a.tif")));
        assert_eq!(data.resolve_source_path("missing.tif"), None);
        assert_eq!(data.resolve_source_path("   "), None);
    }

    #[test]
    fn ap_data_83_an_image_resolves_from_its_first_comma_part_through_apes_cache_then_apexs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let source = put(&root.join("textures\\rock_c.png"), &png4());
        let base = "textures\\rock_c.png,ignored options";
        let data = open(root, vec![image_asset("rock_c", base)]);
        // The settings and the cache path APE and Apex both use for this source and face.
        let raw: Vec<(String, String)> = vec![("baseImage".into(), base.into())];
        let settings = ImageConversionSettings::from_gdt(&raw).unwrap();
        let rel = ap_render_data::conversion::images::cache_relative_path(data.apex_cache.signatures(), &source, &settings, 0).unwrap();
        let ape = root.join("share\\assetconvert\\ToolsGfx\\images\\v20").join(&rel);
        let apex = data.apex_cache.image_dir().join(&rel);

        // Nothing cached and no converter (this install has no DLL): the image is not there, it is not a missing asset,
        // and the reason is the converter's, not the cache's.
        let none = data.resolve_image(&texture("rock_c"));
        assert!(none.image.is_none() && !none.missing);
        assert!(none.converter_blocked, "{:?}", none.error);
        assert!(none.error.as_deref().is_some_and(|e| e.starts_with("Apex can't convert images: ") && e.contains("not found")), "{:?}", none.error);
        assert_eq!(none.source.as_deref(), Some(source.as_path()));

        // Apex's own cache is used when APE has nothing.
        lz4_write_file(&apex, &payload()).unwrap();
        let from_apex = data.resolve_image(&texture("rock_c"));
        assert_eq!(from_apex.origin, CacheOrigin::ApexCache);
        assert_eq!(from_apex.image.as_ref().map(|i| (i.width(), i.height())), Some((4, 4)));

        // APE's cache wins over Apex's when both have it.
        lz4_write_file(&ape, &payload()).unwrap();
        let from_ape = data.resolve_image(&texture("rock_c"));
        assert_eq!(from_ape.origin, CacheOrigin::Ape);
        assert!(from_ape.image.is_some());

        // A stub of four bytes or less is not a cache file, in either place.
        std::fs::write(&ape, [1u8, 2, 3, 4]).unwrap();
        let stub = data.resolve_image(&texture("rock_c"));
        assert_eq!(stub.origin, CacheOrigin::ApexCache);
    }

    #[test]
    fn ap_data_83_an_unknown_image_name_is_missing_and_a_builtin_is_not_a_gdt_asset() {
        let dir = tempfile::tempdir().unwrap();
        let data = open(dir.path(), Vec::new());
        let unknown = data.resolve_image(&texture("nothing_here"));
        assert!(unknown.missing && unknown.image.is_none());
        assert!(unknown.error.as_deref().is_some_and(|e| e.contains("not found in the GDTs")));
        let empty = data.resolve_image(&texture(""));
        assert!(empty.image.is_none() && !empty.missing);
    }

    #[test]
    fn ap_convmsg_fix_a_converter_that_is_not_installed_is_one_message_naming_the_dll() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(&root.join("textures\\rock_c.png"), &png4());
        put(&root.join("textures\\stone_c.png"), &png4());
        let data = open(root, vec![image_asset("rock_c", "textures\\rock_c.png"), image_asset("stone_c", "textures\\stone_c.png")]);
        let want = format!("Apex can't convert images: {} not found", root.join("bin").join(crate::ispc::DLL_NAME).display());
        for name in ["rock_c", "stone_c"] {
            let r = data.resolve_image(&texture(name));
            assert_eq!(r.error.as_deref(), Some(want.as_str()));
            assert!(r.converter_blocked && r.image.is_none() && !r.missing, "{name}");
        }
    }

    /// A DLL under the converter's name that has none of its exports (an MTPlugins proxy whose `_orig` DLL is gone
    /// forwards to nothing), so the failed export is the one the message names.
    #[cfg(windows)]
    #[test]
    fn ap_convmsg_fix_a_dll_without_the_export_names_the_export_and_the_dll() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(&root.join("textures\\rock_c.png"), &png4());
        let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        let dll = put(&root.join("bin\\ispc_texcomp64r.dll"), &std::fs::read(system.join("System32").join("version.dll")).unwrap());
        let data = open(root, vec![image_asset("rock_c", "textures\\rock_c.png")]);
        let r = data.resolve_image(&texture("rock_c"));
        let want = format!("Apex can't convert images: {} has no export CompressBlocksBC1", dll.display());
        assert_eq!(r.error.as_deref(), Some(want.as_str()));
        assert!(r.converter_blocked);
    }

    /// C# loads ispc_texcomp64r.dll only when a BC1/BC3/BC6H/BC7 level is compressed; BC4/BC5 and uncompressed images
    /// never ask for it.
    #[test]
    fn ap_data_83_only_the_formats_that_need_the_dll_fail_without_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(&root.join("textures\\a.png"), &png4());
        let uncomp = image_asset_with("uncomp", "textures\\a.png", &[("semantic", "colorMap"), ("compressionMethod", "uncompressed"), ("noMipMaps", "1")]);
        let bc5 = image_asset_with("bc5", "textures\\a.png", &[("semantic", "Two Channel"), ("noMipMaps", "1")]);
        let bc4 = image_asset_with("bc4", "textures\\a.png", &[("semantic", "One Channel"), ("noMipMaps", "1")]);
        let bc7 = image_asset_with("bc7", "textures\\a.png", &[("semantic", "colorMap"), ("noMipMaps", "1")]);
        let data = open(root, vec![uncomp, bc5, bc4, bc7]);
        for name in ["uncomp", "bc5", "bc4"] {
            let r = data.resolve_image(&texture(name));
            assert!(r.image.is_some() && r.error.is_none() && !r.converter_blocked, "{name}: {:?}", r.error);
            assert_eq!(r.origin, CacheOrigin::ApexConverted, "{name}");
        }
        let want = format!("Apex can't convert images: {} not found", root.join("bin").join(crate::ispc::DLL_NAME).display());
        let r = data.resolve_image(&texture("bc7"));
        assert_eq!(r.error.as_deref(), Some(want.as_str()));
        assert!(r.converter_blocked && r.image.is_none());
    }
}
