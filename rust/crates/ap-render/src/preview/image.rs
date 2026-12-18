//! Decoding images for the image view and the material slots (C# `ImagePreviewLoader`, AP-PREV-09, -12, AP-DATA-102):
//! `.png`, `.tif`/`.tiff` and `.exr` as the converter reads them (ap-render-data), `.tga` here, and level 0 of a `.lz4`
//! image cache (a stock image has no source, only that). The longest side is capped (2048 for the view, 256 for a
//! thumbnail) with the aspect kept. Decoded pixels stay in an LRU of 256 MiB keyed by path + size + mtime, so a tab
//! switch or a channel change only projects again. Blocking: call off the UI thread.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Longest side of the image view.
pub const PREVIEW_SIZE: u32 = 2048;
/// Longest side of a material slot's thumbnail.
pub const THUMBNAIL_SIZE: u32 = 256;
const CACHE_BUDGET: usize = 256 * 1024 * 1024;

/// The extensions an image source may have (C# `PreviewFileResolver.ImageExtensions`).
pub const IMAGE_EXTENSIONS: [&str; 5] = [".tif", ".tiff", ".png", ".tga", ".exr"];

/// How the channels are shown (AP-PREV-10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ChannelMode {
    #[default]
    Rgba,
    R,
    G,
    B,
    A,
    /// A tangent-space normal map with Z rebuilt from X and Y.
    NormalZ,
}

impl ChannelMode {
    pub const ALL: [ChannelMode; 6] = [ChannelMode::Rgba, ChannelMode::R, ChannelMode::G, ChannelMode::B, ChannelMode::A, ChannelMode::NormalZ];

    /// The pill's label and tooltip.
    pub fn pill(self) -> (&'static str, &'static str) {
        match self {
            ChannelMode::Rgba => ("RGB", "Colour"),
            ChannelMode::R => ("R", "Red channel"),
            ChannelMode::G => ("G", "Green channel"),
            ChannelMode::B => ("B", "Blue channel"),
            ChannelMode::A => ("A", "Alpha channel"),
            ChannelMode::NormalZ => ("N", "Normal Z, rebuilt from the normal map's X and Y"),
        }
    }
}

/// RGBA8 pixels at the preview size, and what the source was.
pub struct Decoded {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub source_width: u32,
    pub source_height: u32,
    /// A `.lz4` cache's DXGI format.
    pub dxgi: Option<u32>,
}

/// A projected image, ready to show.
pub struct Loaded {
    /// `width × height × 4`, BGRA.
    pub bgra: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub source_width: u32,
    pub source_height: u32,
    pub dxgi: Option<u32>,
}

/// A shipped normal map keeps x and y in red and green: it opens in the normal-Z view (C# `IsNormalCache`).
pub fn is_normal_cache(path: &Path) -> bool {
    path.to_string_lossy().to_ascii_lowercase().contains("\\texture_normal")
}

/// An image value (`baseImage`) under the install: as given under the root, else under `texture_assets`, else under
/// `model_export` (C# `PreviewFileResolver.ResolveImage`).
pub fn resolve_image(root: &Path, raw: &str) -> Option<PathBuf> {
    use super::files::resolve_relative;
    resolve_relative(root, raw, &IMAGE_EXTENSIONS)
        .or_else(|| resolve_relative(&root.join("texture_assets"), raw, &IMAGE_EXTENSIONS))
        .or_else(|| resolve_relative(&root.join("model_export"), raw, &IMAGE_EXTENSIONS))
}

struct Cache {
    map: HashMap<String, Arc<Decoded>>,
    order: VecDeque<String>,
    bytes: usize,
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Cache { map: HashMap::new(), order: VecDeque::new(), bytes: 0 }))
}

/// Decodes `path` at `max` (or takes it from the cache) and projects it through `mode`. `None` when the file is
/// missing or can't be decoded.
pub fn load(path: &Path, mode: ChannelMode, max: u32) -> Option<Loaded> {
    let decoded = decoded(path, max)?;
    let bgra = project(&decoded, mode);
    Some(Loaded { bgra, width: decoded.width, height: decoded.height, source_width: decoded.source_width, source_height: decoded.source_height, dxgi: decoded.dxgi })
}

/// The decode of `path` at `max`, cached by path + size + mtime.
pub fn decoded(path: &Path, max: u32) -> Option<Arc<Decoded>> {
    let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    let stamp = mtime.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let key = format!("{}|{max}|{stamp}", path.to_string_lossy().to_lowercase());
    {
        let mut c = cache().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(d) = c.map.get(&key).cloned() {
            c.order.retain(|k| k != &key);
            c.order.push_back(key);
            return Some(d);
        }
    }
    let d = Arc::new(decode(path, max)?);
    let mut c = cache().lock().unwrap_or_else(PoisonError::into_inner);
    if !c.map.contains_key(&key) {
        c.bytes += d.rgba.len();
        c.map.insert(key.clone(), d.clone());
        c.order.push_back(key);
        while c.bytes > CACHE_BUDGET && c.order.len() > 1 {
            let Some(oldest) = c.order.pop_front() else { break };
            if let Some(gone) = c.map.remove(&oldest) {
                c.bytes -= gone.rgba.len();
            }
        }
    }
    Some(d)
}

fn ext(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// RGBA8 of the whole source, its size, and a cache's format.
fn read_rgba(path: &Path) -> Option<(u32, u32, Vec<u8>, Option<u32>)> {
    use ap_render_data::conversion::images;
    match ext(path).as_str() {
        "lz4" => {
            let cached = ap_render_data::assets::ImageCache::load_file(path, &ap_render_data::assets::Lz4Files).ok()?;
            let level = cached.faces.first()?.first()?;
            let (w, h) = (usize::try_from(level.width).ok()?, usize::try_from(level.height).ok()?);
            let rgba = images::decode_level(cached.dxgi_format, w, h, &level.data)?;
            Some((w as u32, h as u32, rgba, Some(cached.dxgi_format)))
        }
        "exr" => {
            let (w, h, rgba) = images::load_exr_rgba8(path).ok()?;
            Some((w as u32, h as u32, rgba, None))
        }
        "tga" => {
            let bytes = std::fs::read(path).ok()?;
            let (w, h, rgba) = decode_tga(&bytes)?;
            Some((w, h, rgba, None))
        }
        _ => {
            let img = images::load_source(path).ok()?;
            let rgba = img
                .data
                .chunks(img.channels.max(1))
                .flat_map(|px| {
                    let c = |i: usize| px.get(i).copied();
                    let grey = img.channels < 3;
                    let r = c(0).unwrap_or(0.0);
                    let (g, b) = if grey { (r, r) } else { (c(1).unwrap_or(0.0), c(2).unwrap_or(0.0)) };
                    let a = if img.channels == 4 { c(3).unwrap_or(1.0) } else if img.channels == 2 { c(1).unwrap_or(1.0) } else { 1.0 };
                    [r, g, b, a].map(to_byte)
                })
                .collect();
            Some((img.width as u32, img.height as u32, rgba, None))
        }
    }
}

/// 0..1 as a byte, clipped (HDR to white, negative and NaN to black).
fn to_byte(v: f32) -> u8 {
    if v.is_nan() || v <= 0.0 {
        0
    } else if v >= 1.0 {
        255
    } else {
        (v * 255.0 + 0.5) as u8
    }
}

fn decode(path: &Path, max: u32) -> Option<Decoded> {
    let (w, h, rgba, dxgi) = read_rgba(path)?;
    if w == 0 || h == 0 || rgba.len() < (w as usize) * (h as usize) * 4 {
        return None;
    }
    let (tw, th) = scaled_size(w, h, max);
    let rgba = if (tw, th) == (w, h) { rgba } else { resize(&rgba, w, h, tw, th) };
    Some(Decoded { rgba, width: tw, height: th, source_width: w, source_height: h, dxgi })
}

/// The size with the longest side capped at `max`, aspect kept, each side rounded (at least 1).
pub fn scaled_size(w: u32, h: u32, max: u32) -> (u32, u32) {
    let longest = w.max(h);
    if longest <= max {
        return (w, h);
    }
    let scale = f64::from(max) / f64::from(longest);
    (((f64::from(w) * scale).round() as u32).max(1), ((f64::from(h) * scale).round() as u32).max(1))
}

/// An area-average downscale of RGBA8.
fn resize(src: &[u8], w: u32, h: u32, tw: u32, th: u32) -> Vec<u8> {
    let (w, h, tw, th) = (w as usize, h as usize, tw as usize, th as usize);
    let mut out = vec![0u8; tw * th * 4];
    for ty in 0..th {
        let y0 = ty * h / th;
        let y1 = ((ty + 1) * h / th).max(y0 + 1).min(h);
        for tx in 0..tw {
            let x0 = tx * w / tw;
            let x1 = ((tx + 1) * w / tw).max(x0 + 1).min(w);
            let mut sum = [0u32; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y * w + x) * 4;
                    for (k, s) in sum.iter_mut().enumerate() {
                        *s += u32::from(src[i + k]);
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            let o = (ty * tw + tx) * 4;
            for k in 0..4 {
                out[o + k] = ((sum[k] + n / 2) / n) as u8;
            }
        }
    }
    out
}

/// A Truevision TGA: uncompressed or RLE, truecolour (24/32 bit) or greyscale (8 bit), either origin.
pub fn decode_tga(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.len() < 18 {
        return None;
    }
    let id_len = usize::from(bytes[0]);
    let colormap = bytes[1];
    let kind = bytes[2];
    let w = u32::from(u16::from_le_bytes([bytes[12], bytes[13]]));
    let h = u32::from(u16::from_le_bytes([bytes[14], bytes[15]]));
    let bpp = bytes[16];
    let top = bytes[17] & 0x20 != 0;
    if colormap != 0 || w == 0 || h == 0 || !matches!(kind, 2 | 3 | 10 | 11) {
        return None;
    }
    let grey = matches!(kind, 3 | 11);
    let px = match (grey, bpp) {
        (true, 8) => 1,
        (false, 24) => 3,
        (false, 32) => 4,
        _ => return None,
    };
    let cmap_len = usize::from(u16::from_le_bytes([bytes[5], bytes[6]])) * usize::from(bytes[7]).div_ceil(8);
    let mut at = 18 + id_len + cmap_len;
    let count = (w as usize) * (h as usize);
    let mut raw = Vec::with_capacity(count * px);
    if matches!(kind, 10 | 11) {
        while raw.len() < count * px {
            let head = *bytes.get(at)?;
            at += 1;
            let n = usize::from(head & 0x7f) + 1;
            if head & 0x80 != 0 {
                let p = bytes.get(at..at + px)?;
                at += px;
                for _ in 0..n {
                    raw.extend_from_slice(p);
                }
            } else {
                raw.extend_from_slice(bytes.get(at..at + n * px)?);
                at += n * px;
            }
        }
        raw.truncate(count * px);
    } else {
        raw.extend_from_slice(bytes.get(at..at + count * px)?);
    }
    let mut rgba = vec![0u8; count * 4];
    for y in 0..h as usize {
        let src_row = if top { y } else { h as usize - 1 - y };
        for x in 0..w as usize {
            let s = (src_row * w as usize + x) * px;
            let d = (y * w as usize + x) * 4;
            let p = &raw[s..s + px];
            let (r, g, b, a) = match px {
                1 => (p[0], p[0], p[0], 255),
                3 => (p[2], p[1], p[0], 255),
                _ => (p[2], p[1], p[0], p[3]),
            };
            rgba[d..d + 4].copy_from_slice(&[r, g, b, a]);
        }
    }
    Some((w, h, rgba))
}

fn normal_z() -> &'static [u8] {
    static TABLE: OnceLock<Vec<u8>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = vec![0u8; 256 * 256];
        for r in 0..256usize {
            for g in 0..256usize {
                let nx = r as f64 / 255.0 * 2.0 - 1.0;
                let ny = g as f64 / 255.0 * 2.0 - 1.0;
                let nz2 = 1.0 - nx * nx - ny * ny;
                let nz = if nz2 > 0.0 { nz2.sqrt() } else { 0.0 };
                t[(r << 8) | g] = ((nz * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
        t
    })
}

/// The decode as BGRA through `mode` (C# `ProjectRow`). RGB keeps alpha; every other mode is opaque.
pub fn project(d: &Decoded, mode: ChannelMode) -> Vec<u8> {
    let mut out = Vec::with_capacity(d.rgba.len());
    let z = if mode == ChannelMode::NormalZ { Some(normal_z()) } else { None };
    for p in d.rgba.as_chunks::<4>().0 {
        let (r, g, b, a) = (p[0], p[1], p[2], p[3]);
        let px = match mode {
            ChannelMode::Rgba => [b, g, r, a],
            ChannelMode::R => [r, r, r, 255],
            ChannelMode::G => [g, g, g, 255],
            ChannelMode::B => [b, b, b, 255],
            ChannelMode::A => [a, a, a, 255],
            ChannelMode::NormalZ => [z.map_or(0, |t| t[(usize::from(r) << 8) | usize::from(g)]), g, r, 255],
        };
        out.extend_from_slice(&px);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(rgba: Vec<u8>, w: u32, h: u32) -> Decoded {
        Decoded { rgba, width: w, height: h, source_width: w, source_height: h, dxgi: None }
    }

    #[test]
    fn ap_prev_09_the_longest_side_is_capped_with_the_aspect_kept() {
        assert_eq!(scaled_size(4096, 1024, 2048), (2048, 512));
        assert_eq!(scaled_size(100, 50, 256), (100, 50));
        assert_eq!(scaled_size(3000, 1, 256), (256, 1));
        assert_eq!(scaled_size(1001, 333, 256), (256, 85));
        // A 2×2 averaged to one pixel.
        assert_eq!(resize(&[0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255], 2, 2, 1, 1), vec![128, 128, 128, 255]);
    }

    #[test]
    fn ap_prev_10_channels_project_as_the_c_sharp_does() {
        let d = decoded(vec![10, 20, 30, 40], 1, 1);
        assert_eq!(project(&d, ChannelMode::Rgba), vec![30, 20, 10, 40]);
        assert_eq!(project(&d, ChannelMode::R), vec![10, 10, 10, 255]);
        assert_eq!(project(&d, ChannelMode::G), vec![20, 20, 20, 255]);
        assert_eq!(project(&d, ChannelMode::B), vec![30, 30, 30, 255]);
        assert_eq!(project(&d, ChannelMode::A), vec![40, 40, 40, 255]);
        // A flat normal (0.5, 0.5) rebuilds Z = 1 → 255; x = 1 leaves no Z → 128.
        let flat = decoded(vec![128, 128, 0, 255, 255, 128, 0, 255], 2, 1);
        let n = project(&flat, ChannelMode::NormalZ);
        assert_eq!(n[0], 255);
        assert_eq!(n[4], 128);
        assert_eq!((n[1], n[2]), (128, 128));
        assert_eq!(ChannelMode::NormalZ.pill().1, "Normal Z, rebuilt from the normal map's X and Y");
        assert!(is_normal_cache(Path::new("C:\\stock\\toolsgfx\\Texture_normal\\a.lz4")));
        assert!(!is_normal_cache(Path::new("C:\\stock\\toolsgfx\\Texture_color\\a.lz4")));
    }

    #[test]
    fn ap_prev_09_tga_decodes_either_origin_and_rle() {
        // 2×1, 24 bit, bottom-left origin: BGR pixels.
        let mut raw = vec![0u8; 18];
        raw[2] = 2;
        raw[12] = 2;
        raw[14] = 1;
        raw[16] = 24;
        raw.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
        assert_eq!(decode_tga(&raw), Some((2, 1, vec![3, 2, 1, 255, 6, 5, 4, 255])));
        // RLE grey, 3 pixels of 9.
        let mut rle = vec![0u8; 18];
        rle[2] = 11;
        rle[12] = 3;
        rle[14] = 1;
        rle[16] = 8;
        rle[17] = 0x20;
        rle.extend_from_slice(&[0x82, 9]);
        assert_eq!(decode_tga(&rle), Some((3, 1, vec![9, 9, 9, 255, 9, 9, 9, 255, 9, 9, 9, 255])));
        assert_eq!(decode_tga(&[0; 10]), None);
    }

    #[test]
    fn ap_prev_12_a_decode_is_cached_by_path_size_and_mtime() {
        let tmp = tempfile::tempdir().expect("temp");
        let dir = tmp.path().to_path_buf();
        let path = dir.join("t.tga");
        let mut raw = vec![0u8; 18];
        raw[2] = 2;
        raw[12] = 1;
        raw[14] = 1;
        raw[16] = 32;
        raw.extend_from_slice(&[1, 2, 3, 128]);
        std::fs::write(&path, &raw).expect("write");
        let a = super::decoded(&path, 256).expect("decodes");
        let b = super::decoded(&path, 256).expect("cached");
        assert!(Arc::ptr_eq(&a, &b), "the second load is the cached decode");
        let c = super::decoded(&path, 128).expect("another size");
        assert!(!Arc::ptr_eq(&a, &c));
        assert!(load(&dir.join("missing.png"), ChannelMode::Rgba, 256).is_none());
        std::fs::write(dir.join("bad.png"), b"not a png").expect("write");
        assert!(load(&dir.join("bad.png"), ChannelMode::Rgba, 256).is_none());
    }
}
