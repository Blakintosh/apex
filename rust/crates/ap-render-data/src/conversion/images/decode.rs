//! Source image decoding, as APE's ImageProcessing.cpp gets its pixels (C# `SourceImageLoader`, AP-DATA-76).
//!
//! APE decodes `.tif`, `.tiff` and `.png` with WIC (frame 0, at most 4096 per side): float formats become
//! 128bppRGBAFloat and are copied as they are, everything else becomes 64bppRGBA, scaled by `(float)u16 × (1/65535)`.
//! `.exr` goes through the install's OpenEXR `RgbaInputFile` over the data window: half → float, `v ≤ 0 → 0`.
//!
//! This port decodes in Rust (the `png` and `exr` crates, and [`super::tiff_reader`], which keeps the extra samples
//! WIC reads as alpha) and reproduces WIC's conversions, measured with the oracle's `wic-probe` mode: 8-bit samples
//! widen as `v × 257`, 16-bit grey goes through WIC's gamma round trip ([`wic_gray16`]), 8-bit associated alpha is
//! un-premultiplied as WIC does it ([`wic_unpremultiply8`], grey or RGB), grey replicates into RGB, the first extra sample of an RGB
//! TIFF is alpha (of a grey one only when marked unassociated), a missing alpha is opaque, float grey and RGB get
//! alpha 1, and the decoder follows the content, not the extension. The oracle's decode digests check this against
//! WIC over the install's sources. What isn't measured
//! (16-bit or float associated alpha, CMYK, YCbCr, Lab, half-float TIFF, luminance-chroma EXR) is refused rather than
//! guessed.

use std::io::BufReader;
use std::path::Path;

use super::processing::FloatImage;
use crate::io::{DataError, DataResult};

/// The largest side WIC sources may have.
pub const MAX_DIMENSION: usize = 4096;

/// True for the extensions APE converts.
pub fn is_supported(path: &Path) -> bool {
    matches!(ext(path).as_str(), "tif" | "tiff" | "png" | "exr")
}

fn ext(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Decodes a source image into a 4-channel float image.
pub fn load(path: &Path) -> DataResult<FloatImage> {
    match ext(path).as_str() {
        // WIC picks the decoder by content, so a PNG named .tiff decodes as a PNG.
        "tif" | "tiff" | "png" => {
            let mut magic = [0u8; 8];
            let n = std::io::Read::read(&mut std::fs::File::open(path).map_err(|e| DataError::io(path, e))?, &mut magic)
                .map_err(|e| DataError::io(path, e))?;
            let img = if n >= 8 && magic == *b"\x89PNG\r\n\x1a\n" {
                load_png(path)?
            } else if n >= 4 && (magic[..4] == *b"II*\0" || magic[..4] == *b"MM\0*") {
                load_tiff(path)?
            } else {
                return Err(unsupported(path, "neither a PNG nor a TIFF"));
            };
            check_size(img, path)
        }
        "exr" => load_exr(path),
        _ => Err(DataError::Unsupported(format!("Unsupported image file format '{}'", path.display()))),
    }
}

fn check_size(img: FloatImage, path: &Path) -> DataResult<FloatImage> {
    if img.width > MAX_DIMENSION || img.height > MAX_DIMENSION {
        return Err(DataError::Invalid(format!(
            "Image size ({},{}) exceeds the limit of {MAX_DIMENSION}: '{}'.",
            img.width,
            img.height,
            path.display()
        )));
    }
    Ok(img)
}

fn bad(path: &Path, what: impl std::fmt::Display) -> DataError {
    DataError::Invalid(format!("Can't decode '{}': {what}", path.display()))
}

fn unsupported(path: &Path, what: impl std::fmt::Display) -> DataError {
    DataError::Unsupported(format!("'{}' is {what}, which Apex can't convert like APE.", path.display()))
}

/// 16-bit RGBA samples × (1/65535) (0x37800080), as APE scales WIC's 64bppRGBA.
fn from_rgba16(width: usize, height: usize, rgba: &[u16]) -> FloatImage {
    const SCALE: f32 = 1.0 / 65535.0;
    FloatImage { width, height, channels: 4, data: rgba.iter().map(|&v| f32::from(v) * SCALE).collect() }
}

/// Expands `n`-channel samples (1 grey, 2 grey+alpha, 3 RGB, 4 RGBA) to RGBA16.
fn expand16(samples: impl Iterator<Item = u16>, n: usize, pixels: usize) -> Vec<u16> {
    let s: Vec<u16> = samples.collect();
    let mut out = Vec::with_capacity(pixels * 4);
    for p in s.chunks_exact(n).take(pixels) {
        match n {
            1 => out.extend_from_slice(&[p[0], p[0], p[0], u16::MAX]),
            2 => out.extend_from_slice(&[p[0], p[0], p[0], p[1]]),
            3 => out.extend_from_slice(&[p[0], p[1], p[2], u16::MAX]),
            _ => out.extend_from_slice(&p[..4]),
        }
    }
    out
}

fn load_png(path: &Path) -> DataResult<FloatImage> {
    let file = std::fs::File::open(path).map_err(|e| DataError::io(path, e))?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().map_err(|e| bad(path, e))?;
    let size = reader.output_buffer_size().ok_or_else(|| bad(path, "image too large"))?;
    let mut buf = vec![0u8; size];
    let info = reader.next_frame(&mut buf).map_err(|e| bad(path, e))?;
    let (w, h) = (info.width as usize, info.height as usize);
    let n = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return Err(bad(path, "palette not expanded")),
    };
    let rows = &buf[..info.buffer_size()];
    let line = info.line_size;
    let samples: Vec<u16> = match info.bit_depth {
        png::BitDepth::Sixteen => rows
            .chunks_exact(line)
            .flat_map(|r| r[..w * n * 2].chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])))
            .collect(),
        png::BitDepth::Eight => rows.chunks_exact(line).flat_map(|r| r[..w * n].iter().map(|&b| u16::from(b) * 257)).collect(),
        other => return Err(bad(path, format_args!("{other:?}-bit samples after expansion"))),
    };
    // 16-bit grey (no alpha) is WIC's 16bppGray, which converts through a gamma round trip.
    let samples: Vec<u16> =
        if n == 1 && info.bit_depth == png::BitDepth::Sixteen { samples.into_iter().map(wic_gray16).collect() } else { samples };
    Ok(from_rgba16(w, h, &expand16(samples.into_iter(), n, w * h)))
}

/// WIC's 16bppGray → 64bppRGBA value (see [`super::wic_gray16`]).
pub(crate) fn wic_gray16(v: u16) -> u16 {
    let runs = &super::wic_gray16::GRAY16_RUNS;
    let i = runs.partition_point(|r| r.0 <= v).saturating_sub(1);
    (i32::from(v) + i32::from(runs[i].1)).clamp(0, 65535) as u16
}

/// WIC's un-premultiplication of 8-bit associated alpha (32bppPBGRA → 64bppRGBA), measured with `wic-probe`:
/// `(c × ⌊255·65536 / a⌋) >> 16`, capped at 255, widened; a texel with alpha 0 keeps its colour.
pub(crate) fn wic_unpremultiply8(c: u8, a: u8) -> u16 {
    if a == 0 {
        return u16::from(c) * 257;
    }
    let scale = (255u32 << 16) / u32::from(a);
    ((u32::from(c) * scale) >> 16).min(255) as u16 * 257
}

fn load_tiff(path: &Path) -> DataResult<FloatImage> {
    use super::tiff_reader::Samples;
    let bytes = crate::io::read_all(path)?;
    let t = super::tiff_reader::read(&bytes).map_err(|e| bad(path, e))?;
    let (w, h, n) = (t.width, t.height, t.samples_per_pixel);
    let pixels = w * h;
    let first_extra = t.extra.first().copied();
    let max = ((1u32 << t.bits.min(16)) - 1) as u16;
    // Integer samples to 16 bits as WIC widens them (8-bit v × 257, 1/2/4-bit by replicating up to 8 bits first).
    let widen = |v: u16| -> u16 {
        match t.bits {
            16 => v,
            8 => v * 257,
            b => ((u32::from(v) * 255 / ((1u32 << b) - 1)) * 257) as u16,
        }
    };
    let rgba16: Vec<u16> = match (t.photometric, &t.samples) {
        (0 | 1, Samples::F32(v)) if n == 1 => {
            let data = v.iter().flat_map(|&g| [g, g, g, 1.0]).collect();
            return Ok(FloatImage { width: w, height: h, channels: 4, data });
        }
        (2, Samples::F32(v)) if n == 3 || (n >= 4 && first_extra != Some(1)) => {
            let data = v.chunks_exact(n).flat_map(|p| [p[0], p[1], p[2], if n >= 4 { p[3] } else { 1.0 }]).collect();
            return Ok(FloatImage { width: w, height: h, channels: 4, data });
        }
        (0 | 1, Samples::U8(_) | Samples::U16(_)) => {
            let get = |i: usize| match &t.samples {
                Samples::U8(v) => u16::from(v[i]),
                Samples::U16(v) => v[i],
                Samples::F32(_) => 0,
            };
            let invert = t.photometric == 0;
            let premultiplied = n >= 2 && first_extra == Some(1);
            let alpha = n >= 2 && (first_extra == Some(2) || premultiplied);
            if premultiplied && t.bits != 8 {
                return Err(unsupported(path, "a grey TIFF with premultiplied alpha deeper than 8 bits"));
            }
            let mut out = Vec::with_capacity(pixels * 4);
            for p in 0..pixels {
                let mut g = get(p * n);
                if invert {
                    g = max - g;
                }
                let a = if alpha { get(p * n + 1) } else { max };
                let g = if premultiplied {
                    wic_unpremultiply8(g as u8, a as u8)
                } else if t.bits == 16 && !alpha {
                    wic_gray16(g)
                } else {
                    widen(g)
                };
                out.extend_from_slice(&[g, g, g, if alpha { widen(a) } else { u16::MAX }]);
            }
            out
        }
        (2, Samples::U8(v)) if n >= 3 && t.bits == 8 => {
            let premultiplied = n >= 4 && first_extra == Some(1);
            let mut out = Vec::with_capacity(pixels * 4);
            for p in v.chunks_exact(n) {
                let a = if n >= 4 { p[3] } else { 255 };
                if premultiplied {
                    out.extend_from_slice(&[wic_unpremultiply8(p[0], a), wic_unpremultiply8(p[1], a), wic_unpremultiply8(p[2], a)]);
                } else {
                    out.extend_from_slice(&[u16::from(p[0]) * 257, u16::from(p[1]) * 257, u16::from(p[2]) * 257]);
                }
                out.push(u16::from(a) * 257);
            }
            out
        }
        (2, Samples::U16(v)) if n >= 3 && first_extra != Some(1) => {
            v.chunks_exact(n).flat_map(|p| [p[0], p[1], p[2], if n >= 4 { p[3] } else { u16::MAX }]).collect()
        }
        (3, Samples::U8(v)) if n == 1 => {
            // The 16-bit colour map as WIC hands it on: the top byte of each entry, widened again.
            let map = t.colormap.as_deref().ok_or_else(|| bad(path, "palette without a colour map"))?;
            let count = map.len() / 3;
            let entry = |i: usize, c: usize| map.get(c * count + i).map_or(0, |&e| (e >> 8) * 257);
            v.iter().flat_map(|&i| [entry(i.into(), 0), entry(i.into(), 1), entry(i.into(), 2), u16::MAX]).collect()
        }
        _ => {
            return Err(unsupported(
                path,
                format_args!("a TIFF with photometric {}, {} x {}-bit samples and extra samples {:?}", t.photometric, n, t.bits, t.extra),
            ));
        }
    };
    if rgba16.len() != pixels * 4 {
        return Err(bad(path, "short pixel data"));
    }
    Ok(from_rgba16(w, h, &rgba16))
}

/// The data window as RGBA halves, missing colour channels 0 and a missing alpha 1 (as `RgbaInputFile` fills them).
pub fn read_exr_halves(path: &Path) -> DataResult<(usize, usize, Vec<u16>)> {
    use exr::prelude::{FlatSamples, read_first_flat_layer_from_file};
    let mut magic = [0u8; 4];
    std::io::Read::read_exact(&mut std::fs::File::open(path).map_err(|e| DataError::io(path, e))?, &mut magic)
        .map_err(|_| DataError::Invalid(format!("Not an OpenEXR file: '{}'.", path.display())))?;
    if magic != [0x76, 0x2F, 0x31, 0x01] {
        return Err(DataError::Invalid(format!("Not an OpenEXR file: '{}'.", path.display())));
    }
    let image = read_first_flat_layer_from_file(path).map_err(|e| bad(path, e))?;
    let layer = &image.layer_data;
    let (w, h) = (layer.size.width(), layer.size.height());
    let names: Vec<String> = layer.channel_data.list.iter().map(|c| c.name.to_string()).collect();
    if names.iter().any(|n| n == "Y" || n == "RY" || n == "BY") {
        return Err(unsupported(path, "a luminance/chroma EXR"));
    }
    let mut halves = vec![0u16; w * h * 4];
    for px in halves.chunks_exact_mut(4) {
        px[3] = half::f16::ONE.to_bits();
    }
    for (c, name) in ["R", "G", "B", "A"].iter().enumerate() {
        let Some(ch) = layer.channel_data.list.iter().find(|ch| ch.name.to_string() == *name) else { continue };
        let values: Vec<u16> = match &ch.sample_data {
            FlatSamples::F16(v) => v.iter().map(|h| h.to_bits()).collect(),
            FlatSamples::F32(v) => v.iter().map(|f| half::f16::from_f32(*f).to_bits()).collect(),
            FlatSamples::U32(v) => v.iter().map(|&u| half::f16::from_f32(u as f32).to_bits()).collect(),
        };
        for (i, v) in values.into_iter().enumerate().take(w * h) {
            halves[4 * i + c] = v;
        }
    }
    Ok((w, h, halves))
}

/// An EXR read as [`load`] reads it, as RGBA8 for display (C# `LoadExrRgba8`): each value ≥ 1 is 255, above 0 is
/// `(byte)(v × 255 + 0.5)`, anything else (negative, NaN) 0. Goes from the halves straight to bytes.
pub fn load_exr_rgba8(path: &Path) -> DataResult<(usize, usize, Vec<u8>)> {
    let (w, h, halves) = read_exr_halves(path)?;
    let rgba = halves
        .iter()
        .map(|&b| {
            let v = half::f16::from_bits(b).to_f32();
            if v >= 1.0 {
                255
            } else if v > 0.0 {
                (v * 255.0 + 0.5) as u8
            } else {
                0
            }
        })
        .collect();
    Ok((w, h, rgba))
}

fn load_exr(path: &Path) -> DataResult<FloatImage> {
    let (w, h, halves) = read_exr_halves(path)?;
    let data = halves
        .iter()
        .map(|&b| {
            let v = half::f16::from_bits(b).to_f32();
            if v <= 0.0 { 0.0 } else { v }
        })
        .collect();
    Ok(FloatImage { width: w, height: h, channels: 4, data })
}
