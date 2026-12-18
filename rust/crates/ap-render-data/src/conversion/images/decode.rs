//! Source image decoding, as APE's ImageProcessing.cpp gets its pixels (C# `SourceImageLoader`, AP-DATA-76).
//!
//! APE decodes `.tif`, `.tiff` and `.png` with WIC (frame 0, at most 4096 per side): float formats become
//! 128bppRGBAFloat and are copied as they are, everything else becomes 64bppRGBA, scaled by `(float)u16 × (1/65535)`.
//! `.exr` goes through the install's OpenEXR `RgbaInputFile` over the data window: half → float, `v ≤ 0 → 0`.
//!
//! This port does the same calls: [`super::wic`] drives WIC (so every format WIC converts is accepted, CMYK, YCbCr,
//! Lab, premultiplied and half-float included) and [`super::openexr`] loads the install's `openexr64r.dll` under one
//! global lock. [`set_install_root`] names the install the EXR reader uses.

use std::path::Path;

use super::processing::FloatImage;
use crate::io::{DataError, DataResult};

/// The largest side WIC sources may have.
pub const MAX_DIMENSION: usize = 4096;

/// Names the install whose `bin\openexr64r.dll` reads `.exr` sources.
pub fn set_install_root(root: &Path) {
    #[cfg(windows)]
    super::openexr::set_install_root(root);
    #[cfg(not(windows))]
    let _ = root;
}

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
        "tif" | "tiff" | "png" => load_wic(path),
        "exr" => load_exr(path),
        _ => Err(DataError::Unsupported(format!("Unsupported image file format '{}'", path.display()))),
    }
}

#[cfg(windows)]
fn load_wic(path: &Path) -> DataResult<FloatImage> {
    super::wic::load(path)
}

#[cfg(not(windows))]
fn load_wic(path: &Path) -> DataResult<FloatImage> {
    Err(DataError::Unsupported(format!("'{}' needs WIC, which only Windows has.", path.display())))
}

/// The data window as RGBA halves (`RgbaInputFile`: missing colour channels 0, a missing alpha 1).
#[cfg(windows)]
pub fn read_exr_halves(path: &Path) -> DataResult<(usize, usize, Vec<u16>)> {
    check_exr_magic(path)?;
    super::openexr::read_halves(path)
}

/// The data window as RGBA halves.
#[cfg(not(windows))]
pub fn read_exr_halves(path: &Path) -> DataResult<(usize, usize, Vec<u16>)> {
    Err(DataError::Unsupported(format!("'{}' needs the install's OpenEXR DLL, which only Windows runs.", path.display())))
}

/// Imf throws C++ exceptions on bad files; the magic is checked first so the common failure is a plain one.
#[cfg(windows)]
fn check_exr_magic(path: &Path) -> DataResult<()> {
    let mut magic = [0u8; 4];
    let ok = std::fs::File::open(path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut magic)).is_ok();
    if !ok || magic != [0x76, 0x2F, 0x31, 0x01] {
        return Err(DataError::Invalid(format!("Not an OpenEXR file: '{}'.", path.display())));
    }
    Ok(())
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
