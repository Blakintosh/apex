//! Reader and index for the ToolsGfx image cache, `images\v20\<settings>\<src>_<face>_<hash>.lz4` (C# `ImageCache`). The
//! hash is the signature of the source image file (nothing else is mixed in); the folder encodes the conversion
//! settings. Lookups prefer an exact (name, hash) match and fall back to name-only matches.
//!
//! Hashes are held as the 32-digit lower-case file-name text of a `CacheHash` (`to_file_name`); `FileSigner` is how a
//! source file's hash comes in (`hashing::Signatures` implements it).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use ap_gdt::parse::fold_key;

use super::dxgi;
use super::{PayloadReader, Result};
use crate::io::DataError;
use crate::io::ByteReader;

pub use crate::techsets::ImageClass;

/// Names a source file's cache hash (C# `CacheKeys.FileSignature`): 32 lower-case hex digits, or `None` when the file
/// cannot be read. `Signatures` (the cache pipeline's memoised signer) is one.
pub trait FileSigner: Send + Sync {
    fn file_signature(&self, path: &Path) -> Option<String>;
}

impl FileSigner for crate::hashing::Signatures {
    fn file_signature(&self, path: &Path) -> Option<String> {
        crate::hashing::Signatures::file_signature(self, path).ok().map(|h| h.to_file_name())
    }
}

/// One mip level of one face, tightly packed (BC: 4x4 blocks row-major).
#[derive(Clone, Debug)]
pub struct ImageLevel {
    pub width: i32,
    pub height: i32,
    /// The cache's bits-per-pixel field (4 for BC1/BC4, 8 for BC3/BC6H/BC7/R8, 16, 32, 64).
    pub bits_per_pixel: i32,
    pub data: Vec<u8>,
}

impl ImageLevel {
    /// `D3D11_SUBRESOURCE_DATA.SysMemPitch`: `(w*bpp)/8`, x4 for block-compressed formats (one row of blocks).
    pub fn row_pitch(&self, dxgi_format: u32) -> i32 {
        if dxgi::is_block_compressed(dxgi_format) {
            ((self.width + 3) / 4).max(1) * dxgi::block_bytes(dxgi_format) as i32
        } else {
            self.width * self.bits_per_pixel / 8
        }
    }
}

/// A decoded ToolsGfx image v20 (one file = one face; cubes carry six).
#[derive(Clone, Debug)]
pub struct CachedImage {
    /// `DXGI_FORMAT` of every level.
    pub dxgi_format: u32,
    /// 0, 1 or 2 (probably opaque / punch-through / full alpha; default 2).
    pub alpha_type: u32,
    /// Faces (array slices) x mip levels, largest level first. 2D textures have one face.
    pub faces: Vec<Vec<ImageLevel>>,
    /// True when the image was assembled from six face files (TextureCube, ArraySize 6).
    pub is_cube: bool,
    /// The cache files this image was read from (one per face).
    pub cache_paths: Vec<PathBuf>,
}

impl CachedImage {
    pub fn width(&self) -> i32 {
        self.faces[0][0].width
    }

    pub fn height(&self) -> i32 {
        self.faces[0][0].height
    }

    pub fn mip_count(&self) -> usize {
        self.faces[0].len()
    }

    pub fn array_size(&self) -> usize {
        self.faces.len()
    }

    /// Subresources in D3D11 order (`index = mip + face * mip_count`), ready for `D3D11_SUBRESOURCE_DATA`.
    pub fn subresources(&self) -> impl Iterator<Item = (usize, usize, &ImageLevel)> {
        self.faces.iter().enumerate().flat_map(|(f, levels)| levels.iter().enumerate().map(move |(m, l)| (f, m, l)))
    }

    /// Parses an image v20 payload: `u32 dxgiFormat; u32 alphaType; u32 levelCount; { u32 w, h, bpp; u8 data[(w*h*bpp)>>3]; }[levelCount]`.
    pub fn parse_payload(data: &[u8], label: &str) -> Result<(u32, u32, Vec<ImageLevel>)> {
        let mut r = ByteReader::new(data, label);
        let format = r.u32()?;
        let alpha = r.u32()?;
        let count = r.count(12)?;
        let mut levels = Vec::with_capacity(count);
        for i in 0..count {
            let (w, h, bpp) = (r.u32()? as i32, r.u32()? as i32, r.u32()? as i32);
            let size = (i64::from(w) * i64::from(h) * i64::from(bpp)) >> 3;
            if size > r.remaining() as i64 {
                return Err(DataError::Invalid(format!("{label}: level {i} ({w}x{h} @ {bpp} bpp) overruns the file.")));
            }
            if size < 0 {
                return Err(DataError::Invalid(format!("{label}: level {i} ({w}x{h} @ {bpp} bpp) has a negative size.")));
            }
            levels.push(ImageLevel { width: w, height: h, bits_per_pixel: bpp, data: r.bytes(size as usize)?.to_vec() });
        }
        r.expect_end()?;
        Ok((format, alpha, levels))
    }

    /// A one-line description: `BC7_UNORM 256x256 mips 9`.
    pub fn describe(&self) -> String {
        let extra = if self.is_cube {
            " cube".to_string()
        } else if self.array_size() > 1 {
            format!(" x{}", self.array_size())
        } else {
            String::new()
        };
        format!("{} {}x{} mips {}{}", dxgi::name(self.dxgi_format), self.width(), self.height(), self.mip_count(), extra)
    }
}

/// One file in the image cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageCacheEntry {
    /// Settings folder, e.g. `Texture_color_mipAvg`.
    pub settings_directory: String,
    /// Source image file name with extension (`foo_c.png`).
    pub source_file_name: String,
    /// 0 for 2D; 0..5 for cube faces.
    pub face: usize,
    /// Signature of the source file (32 lower-case hex digits).
    pub hash: String,
    /// Absolute path of the .lz4.
    pub path: PathBuf,
}

impl ImageCacheEntry {
    /// Image type token (`Texture`, `Cube`, ...), the first part of the settings folder.
    pub fn image_type(&self) -> &str {
        self.settings_directory.split('_').next().unwrap_or("")
    }

    /// Class token (`color`, `normal`, ...), the second part of the settings folder.
    pub fn class_token(&self) -> &str {
        self.settings_directory.split('_').nth(1).unwrap_or("")
    }

    pub fn last_write(&self) -> SystemTime {
        fs::metadata(&self.path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH)
    }
}

/// Settings that name an image cache folder (asset_caches.md 6.1). Only the folder name depends on these; the file
/// header alone is enough to load a cached image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageSettings {
    pub image_type: usize,
    pub class: ImageClass,
    pub compression: u32,
    pub clamp_u: bool,
    pub clamp_v: bool,
    pub mip_mode: usize,
    pub mip_base: u32,
    pub normal_variance: u32,
    pub premultiplied_alpha: bool,
}

impl ImageSettings {
    pub fn new(image_type: usize, class: ImageClass) -> ImageSettings {
        ImageSettings {
            image_type,
            class,
            compression: 0,
            clamp_u: false,
            clamp_v: false,
            mip_mode: 0,
            mip_base: 0,
            normal_variance: 100,
            premultiplied_alpha: false,
        }
    }

    /// `ImageTypeName_Semantic[_uncomp|_lowColor|_noAlpha][_clampUV|_clampU|_clampV]_mipMode[_mipBaseN][_varN][_premul]`.
    pub fn to_directory_name(&self) -> String {
        const TYPE_NAMES: [&str; 5] = ["Texture", "TextureArray", "Cube", "CubeArray", "Volume"];
        const MIP_MODES: [&str; 7] = ["_mipAvg", "_mipLum", "_mipAlpha", "_mipLumAlpha", "_mipMax", "_mipPunchThru", "_mipNone"];
        let mut s = String::new();
        s.push_str(TYPE_NAMES.get(self.image_type).copied().unwrap_or("Texture"));
        s.push('_');
        s.push_str(self.class.cache_token());
        if self.compression == 5 {
            s.push_str("_uncomp");
        } else if self.class == ImageClass::Color && self.compression == 3 {
            s.push_str("_lowColor");
        } else if self.class == ImageClass::Color && self.compression == 4 {
            s.push_str("_noAlpha");
        }
        if self.clamp_u && self.clamp_v {
            s.push_str("_clampUV");
        } else if self.clamp_u {
            s.push_str("_clampU");
        } else if self.clamp_v {
            s.push_str("_clampV");
        }
        s.push_str(MIP_MODES.get(self.mip_mode).copied().unwrap_or("_mipAvg"));
        if self.mip_base != 0 {
            s.push_str(&format!("_mipBase{}", self.mip_base));
        }
        if self.class == ImageClass::Normal {
            s.push_str(&format!("_var{}", self.normal_variance));
        }
        if self.premultiplied_alpha {
            s.push_str("_premul");
        }
        s
    }
}

type Index = HashMap<String, Vec<ImageCacheEntry>>;

/// Reader and index for `share\assetconvert\ToolsGfx\images\v20`.
pub struct ImageCache {
    root: PathBuf,
    extra_roots: Vec<PathBuf>,
    texture_assets_dir: PathBuf,
    signer: Arc<dyn FileSigner>,
    index: Mutex<Option<Arc<Index>>>,
}

const CUBE_SUFFIXES: [&str; 6] = ["_ft", "_bk", "_lf", "_rt", "_up", "_dn"];

impl ImageCache {
    /// `root` is the `images\v20` folder; `texture_assets_dir` the install's `texture_assets` (built-in images resolve
    /// under it); `extra_roots` are further `images\v20` folders indexed after `root` (the stock cache's), whose
    /// name-only matches compete like APE's own files.
    pub fn new(root: PathBuf, texture_assets_dir: PathBuf, extra_roots: Vec<PathBuf>, signer: Arc<dyn FileSigner>) -> ImageCache {
        ImageCache { root, extra_roots, texture_assets_dir, signer, index: Mutex::new(None) }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn extra_roots(&self) -> &[PathBuf] {
        &self.extra_roots
    }

    pub fn texture_assets_dir(&self) -> &Path {
        &self.texture_assets_dir
    }

    /// Loads one cache file (a single face).
    pub fn load_file(path: &Path, reader: &dyn PayloadReader) -> Result<CachedImage> {
        let payload = reader.read_payload(path)?;
        Self::from_payload(&payload, path)
    }

    /// As `load_file` for the file's already decompressed payload.
    pub fn from_payload(payload: &[u8], path: &Path) -> Result<CachedImage> {
        let (format, alpha, levels) = CachedImage::parse_payload(payload, &path.to_string_lossy())?;
        Ok(CachedImage { dxgi_format: format, alpha_type: alpha, faces: vec![levels], is_cube: false, cache_paths: vec![path.to_path_buf()] })
    }

    /// Loads six face files as one cube (face index = D3D array slice).
    pub fn load_cube(face_paths: &[PathBuf], reader: &dyn PayloadReader) -> Result<CachedImage> {
        if face_paths.len() != 6 {
            return Err(DataError::Invalid("A cube needs exactly six face files.".into()));
        }
        let mut faces: Vec<Vec<ImageLevel>> = Vec::with_capacity(6);
        let (mut format, mut alpha) = (0, 0);
        for (i, path) in face_paths.iter().enumerate() {
            let payload = reader.read_payload(path)?;
            let (f, a, levels) = CachedImage::parse_payload(&payload, &path.to_string_lossy())?;
            if i == 0 {
                format = f;
                alpha = a;
            } else if f != format || levels.len() != faces[0].len() {
                return Err(DataError::Invalid(format!("Cube face {i} ({}) does not match face 0.", path.display())));
            }
            faces.push(levels);
        }
        Ok(CachedImage { dxgi_format: format, alpha_type: alpha, faces, is_cube: true, cache_paths: face_paths.to_vec() })
    }

    /// Every cache entry whose source file name matches (case-insensitive), across all settings folders.
    pub fn find_by_source_name(&self, source_file_name: &str) -> Vec<ImageCacheEntry> {
        let index = self.ensure_index();
        index.get(fold_key(file_name(source_file_name)).as_ref()).cloned().unwrap_or_default()
    }

    /// Finds the cache entry for a source image file: hashes it and matches (file name, hash). With several settings
    /// folders for the same file, `settings_directory` wins, then entries whose class token matches `image_class`, then
    /// the newest file. Falls back to a name-only match (newest) when the source is missing or was edited since
    /// conversion; the flag says which case applied (true = exact).
    pub fn find(
        &self,
        source_file_path: &str,
        image_class: Option<ImageClass>,
        settings_directory: Option<&str>,
        face: usize,
    ) -> Option<(ImageCacheEntry, bool)> {
        let mut candidates: Vec<ImageCacheEntry> =
            self.find_by_source_name(source_file_path).into_iter().filter(|e| e.face == face).collect();
        if candidates.is_empty() {
            return None;
        }
        let mut exact = false;
        if Path::new(source_file_path).is_file()
            && let Some(sig) = self.signer.file_signature(Path::new(source_file_path))
        {
            let hashed: Vec<_> = candidates.iter().filter(|e| e.hash == sig).cloned().collect();
            if !hashed.is_empty() {
                exact = true;
                candidates = hashed;
            }
        }
        Some((pick(candidates, image_class, settings_directory), exact))
    }

    /// Finds and loads a 2D image by its source file (see `find`); `None` when not cached.
    pub fn load(
        &self,
        source_file_path: &str,
        image_class: Option<ImageClass>,
        settings_directory: Option<&str>,
        reader: &dyn PayloadReader,
    ) -> Result<Option<CachedImage>> {
        match self.find(source_file_path, image_class, settings_directory, 0) {
            Some((e, _)) => Self::load_file(&e.path, reader).map(Some),
            None => Ok(None),
        }
    }

    /// Loads a cube map from its base source path (`sky_ft.exr` ... or the path of any face): the six faces come from
    /// `_ft,_bk,_lf,_rt,_up,_dn` files, cache face index 0..5.
    pub fn load_cube_from_source(
        &self,
        any_face_source_path: &str,
        image_class: Option<ImageClass>,
        reader: &dyn PayloadReader,
    ) -> Result<Option<CachedImage>> {
        let (dir, name) = match any_face_source_path.rfind(['\\', '/']) {
            Some(i) => (&any_face_source_path[..=i], &any_face_source_path[i + 1..]),
            None => ("", any_face_source_path),
        };
        let (mut stem, ext) = match name.rfind('.') {
            Some(i) => (&name[..i], &name[i..]),
            None => (name, ""),
        };
        for s in CUBE_SUFFIXES {
            if stem.len() >= s.len() && stem[stem.len() - s.len()..].eq_ignore_ascii_case(s) && stem.is_char_boundary(stem.len() - s.len()) {
                stem = &stem[..stem.len() - s.len()];
                break;
            }
        }
        let mut paths = Vec::with_capacity(6);
        for (i, suffix) in CUBE_SUFFIXES.iter().enumerate() {
            let src = format!("{dir}{stem}{suffix}{ext}");
            match self.find(&src, image_class, None, i) {
                Some((e, _)) => paths.push(e.path),
                None => return Ok(None),
            }
        }
        Self::load_cube(&paths, reader).map(Some)
    }

    /// Drops the folder index (call after APE converted new images).
    pub fn invalidate_index(&self) {
        if let Ok(mut g) = self.index.lock() {
            *g = None;
        }
    }

    fn ensure_index(&self) -> Arc<Index> {
        let mut guard = match self.index.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if let Some(i) = guard.as_ref() {
            return Arc::clone(i);
        }
        let index = Arc::new(self.build_index());
        *guard = Some(Arc::clone(&index));
        index
    }

    fn build_index(&self) -> Index {
        let mut dirs: Vec<PathBuf> = Vec::new();
        for root in std::iter::once(&self.root).chain(self.extra_roots.iter()) {
            if let Ok(rd) = fs::read_dir(root) {
                dirs.extend(rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()));
            }
        }
        // ~140 settings folders, ~30k files: list the folders in parallel, then merge in folder order.
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(16).min(dirs.len().max(1));
        let mut per_dir: Vec<Vec<ImageCacheEntry>> = vec![Vec::new(); dirs.len()];
        let chunk = dirs.len().div_ceil(threads.max(1)).max(1);
        std::thread::scope(|scope| {
            for (dirs, out) in dirs.chunks(chunk).zip(per_dir.chunks_mut(chunk)) {
                scope.spawn(move || {
                    for (dir, slot) in dirs.iter().zip(out.iter_mut()) {
                        *slot = list_folder(dir);
                    }
                });
            }
        });
        let mut map: Index = HashMap::new();
        for entry in per_dir.into_iter().flatten() {
            map.entry(fold_key(&entry.source_file_name).into_owned()).or_default().push(entry);
        }
        map
    }
}

fn list_folder(dir: &Path) -> Vec<ImageCacheEntry> {
    let settings = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut entries = Vec::new();
    for f in rd.flatten() {
        let path = f.path();
        let name = f.file_name().to_string_lossy().into_owned();
        if !name.to_ascii_lowercase().ends_with(".lz4") {
            continue;
        }
        if let Some((source, face, hash)) = parse_file_name(&name) {
            entries.push(ImageCacheEntry { settings_directory: settings.clone(), source_file_name: source, face, hash, path });
        }
    }
    entries
}

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// `<src>_<digit>_<32 hex>.lz4` (extension and hex case-insensitive): the source name, face and hash.
pub fn parse_file_name(name: &str) -> Option<(String, usize, String)> {
    const SUFFIX: usize = 3 + 32 + 4;
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= SUFFIX || !name.to_ascii_lowercase().ends_with(".lz4") {
        return None;
    }
    let tail = &chars[chars.len() - SUFFIX..];
    if tail[0] != '_' || !tail[1].is_ascii_digit() || tail[2] != '_' {
        return None;
    }
    let hash: String = tail[3..35].iter().collect();
    if hash.len() != 32 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let source: String = chars[..chars.len() - SUFFIX].iter().collect();
    Some((source, tail[1] as usize - '0' as usize, hash.to_ascii_lowercase()))
}

fn pick(candidates: Vec<ImageCacheEntry>, image_class: Option<ImageClass>, settings_directory: Option<&str>) -> ImageCacheEntry {
    if let Some(dir) = settings_directory
        && let Some(e) = candidates.iter().find(|e| e.settings_directory.eq_ignore_ascii_case(dir))
    {
        return e.clone();
    }
    let mut pool: Vec<&ImageCacheEntry> = candidates.iter().collect();
    if let Some(c) = image_class {
        let token = c.cache_token();
        let by_class: Vec<&ImageCacheEntry> = candidates.iter().filter(|e| e.class_token().eq_ignore_ascii_case(token)).collect();
        if !by_class.is_empty() {
            pool = by_class;
        }
    }
    // Newest first; among equal times the earliest listed (a stable descending sort's first).
    let mut best = pool[0];
    let mut best_time = best.last_write();
    for e in &pool[1..] {
        let t = e.last_write();
        if t > best_time {
            best = e;
            best_time = t;
        }
    }
    best.clone()
}
