//! Source image → the ToolsGfx image cache v20 payload (C# `ImageConverter`, `BlockCompression`; APE
//! `ToolsGfx_Image_LoadOrConvert` 0x1403ED1F0 and `Image_GenerateMipChain` 0x1403EC470, conversion.md §2;
//! AP-DATA-73..81).
//!
//! The payload is `u32 dxgi, u32 alphaType, u32 levels, {u32 w, h, bpp; data}[]`. Everything up to the block encoder is
//! here, in Rust. BC4 and BC5 are APE's own encoder ([`ldxt`]); BC1, BC3, BC6H and BC7 are Intel's ISPC texture
//! compressor, which APE loads from the install's `bin\ispc_texcomp64r.dll`. Its output depends on that build, so it
//! isn't re-implemented: the caller hands in an [`IspcCompressor`] that calls the DLL (that FFI lives outside this crate). The only
//! `unsafe` here is the source decoders' WIC and OpenEXR calls ([`wic`], [`openexr`]).

mod block_decoder;
mod decode;
mod ldxt;
mod processing;
#[cfg(windows)]
mod openexr;
mod settings;
#[cfg(windows)]
mod wic;

use std::path::{Path, PathBuf};

use rayon::prelude::*;

pub use block_decoder::decode as decode_level;
pub use decode::{MAX_DIMENSION, is_supported, load as load_source, load_exr_rgba8, read_exr_halves, set_install_root};
pub use processing::{FloatImage, PackedLevel};
pub use settings::{ImageConversionSettings, ImageType, MIP_NONE, Semantic, UNCOMPRESSED, semantic_of};

use crate::hashing::Signatures;
use crate::io::{DataError, DataResult};
use processing as ip;

/// The block formats the ISPC texture compressor makes for APE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IspcFormat {
    /// `CompressBlocksBC1` (DXGI 71/72).
    Bc1,
    /// `CompressBlocksBC3` (DXGI 77/78).
    Bc3,
    /// `CompressBlocksBC6H` with `GetProfile_bc6h_fast` (DXGI 95).
    Bc6h,
    /// `CompressBlocksBC7` with `GetProfile_fast` (DXGI 98/99, opaque).
    Bc7Fast,
    /// `CompressBlocksBC7` with `GetProfile_alpha_fast` (DXGI 98/99, alphaType ≠ 0).
    Bc7AlphaFast,
}

/// The ISPC texture compressor APE uses (`ispc_texcomp64r.dll`).
///
/// APE calls it one row of 4x4 blocks at a time, `rgba_surface { ptr = row, width, height = 4, stride = width ×
/// bytesPerPixel }`, as its parallel_for body 0x14040A3F0 does; an implementation should do the same.
pub trait IspcCompressor: Sync {
    /// Compresses `src` (`width × height` texels of `bytes_per_pixel`: 4 for RGBA8, 8 for RGBA16F) into `dst`
    /// (`(width/4) × (height/4)` blocks of 8 bytes for BC1, else 16).
    fn compress(&self, format: IspcFormat, src: &[u8], width: usize, height: usize, bytes_per_pixel: usize, dst: &mut [u8]) -> DataResult<()>;
}

/// Cube face file suffixes (`gCubeNameSuffixes`); face index = array slice.
pub const CUBE_FACE_SUFFIXES: [&str; 6] = ["_ft", "_bk", "_lf", "_rt", "_up", "_dn"];

/// The source file of cube face `face`: the first `_ft` in the base image's path replaced by the face's suffix
/// (0x1403ED010). `None` when the path has no `_ft`.
pub fn cube_face_path(base_image_path: &str, face: usize) -> Option<String> {
    let i = base_image_path.find(CUBE_FACE_SUFFIXES[0])?;
    Some(format!("{}{}{}", &base_image_path[..i], CUBE_FACE_SUFFIXES.get(face)?, &base_image_path[i + 3..]))
}

/// The cache file name `<srcFileName>_<face>_<Sig(src)>.lz4` of one face's source file.
pub fn cache_file_name(signatures: &Signatures, source: &Path, face: usize) -> DataResult<String> {
    let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(format!("{name}_{face}_{}.lz4", signatures.file_signature(source)?.to_file_name()))
}

/// The cache path `<settingsDir>\<file>` relative to `images\v20`.
pub fn cache_relative_path(signatures: &Signatures, source: &Path, settings: &ImageConversionSettings, face: usize) -> DataResult<PathBuf> {
    Ok(PathBuf::from(settings.settings_directory()).join(cache_file_name(signatures, source, face)?))
}

/// Converts one face (a 2D texture is face 0; a cube face passes its own source file, see [`cube_face_path`]) into
/// the v20 payload.
pub fn convert_face(source: &Path, settings: &ImageConversionSettings, face: usize, ispc: &dyn IspcCompressor) -> DataResult<Vec<u8>> {
    let img = decode::load(source)?;
    convert_image(img, settings, face, &source.display().to_string(), ispc)
}

/// A 2D image converted for showing now, while its real conversion runs elsewhere: the same decode, colour handling
/// and mip chain as [`convert_face`], but left uncompressed (the block encoder is the slow part: seconds for a large
/// colour map, on one core) and with its largest level at most `max_side` texels a side (uncompressed levels are
/// four to eight times the size of compressed ones). The payload's format is the uncompressed one of the image's
/// semantic, which samples as the compressed one does.
pub fn convert_face_provisional(source: &Path, settings: &ImageConversionSettings, max_side: usize) -> DataResult<Vec<u8>> {
    let img = decode::load(source)?;
    let mut s = *settings;
    s.compression = UNCOMPRESSED;
    if s.mip_mode != MIP_NONE {
        while (img.width.max(img.height) >> s.mip_base) > max_side {
            s.mip_base += 1;
        }
    }
    convert_image(img, &s, 0, &source.display().to_string(), &NoIspc)
}

/// [`convert_face`] for an already decoded 4-channel source (consumed).
pub fn convert_image(
    mut img: FloatImage,
    s: &ImageConversionSettings,
    face: usize,
    label: &str,
    ispc: &dyn IspcCompressor,
) -> DataResult<Vec<u8>> {
    let is_cube = s.image_type == ImageType::Cube;
    let mut mip_base = s.mip_base;
    let compress = s.compression != UNCOMPRESSED;
    let min_dim = if compress { 4 } else { 1 };
    if (img.width >> mip_base) < min_dim || (img.height >> mip_base) < min_dim {
        mip_base = 0;
    }
    if img.width == 0 || img.height == 0 {
        return Err(DataError::Invalid(format!("Invalid image size ({}x{}) for image '{label}'", img.width, img.height)));
    }
    if is_cube {
        if img.width != img.height {
            return Err(DataError::Invalid(format!("Invalid cube image size ({}x{}) for image '{label}'", img.width, img.height)));
        }
        ip::orient_cube_face(&mut img, face);
    }

    let mut dxgi = match s.semantic {
        Semantic::HdrColor => 10,
        Semantic::Scalar => {
            img = ip::to_scalar(&img);
            61
        }
        Semantic::DualScalar => {
            img = ip::keep_channels(&img, 2);
            49
        }
        Semantic::QuadScalar => 28,
        Semantic::Normal => {
            ip::prepare_normals(&mut img);
            28
        }
        Semantic::Lut => 24,
        Semantic::Color => {
            ip::srgb_to_linear(&mut img);
            if s.premultiplied_alpha {
                ip::premultiply(&mut img);
            }
            29
        }
    };

    let (w0, h0) = (img.width >> mip_base, img.height >> mip_base);
    if compress {
        if s.mip_mode != MIP_NONE && (!w0.is_power_of_two() || !h0.is_power_of_two()) {
            return Err(DataError::Invalid(format!("Can't compress image '{label}'. Dimensions must be power of 2")));
        }
        if w0 & 3 != 0 || h0 & 3 != 0 {
            return Err(DataError::Invalid(format!("Can't compress image '{label}'. Dimensions must be multiple of 4")));
        }
    }

    let alpha_type = if is_cube || s.semantic == Semantic::QuadScalar {
        2
    } else if s.semantic == Semantic::Color {
        ip::compute_alpha_type(&img)
    } else {
        0
    };

    if compress {
        dxgi = match s.semantic {
            Semantic::Scalar => 80,
            Semantic::DualScalar => 83,
            Semantic::QuadScalar | Semantic::Normal => 98,
            Semantic::HdrColor => 95,
            _ if s.compression == 3 => {
                if alpha_type == 2 {
                    78
                } else {
                    72
                }
            }
            _ if s.compression == 4 => 72,
            _ => 99,
        };
    }

    let levels = generate_mip_chain(img, dxgi, alpha_type, s, mip_base, compress, label, ispc)?;
    Ok(write_payload(dxgi, alpha_type, &levels))
}

/// Image_GenerateMipChain (0x1403EC470).
#[allow(clippy::too_many_arguments)]
fn generate_mip_chain(
    mut img: FloatImage,
    dxgi: u32,
    alpha_type: u32,
    s: &ImageConversionSettings,
    mip_base: u32,
    compress: bool,
    label: &str,
    ispc: &dyn IspcCompressor,
) -> DataResult<Vec<PackedLevel>> {
    let min_dim = if compress { 4 } else { 1 };
    let normal = s.semantic == Semantic::Normal;
    let filter_mode = if s.mip_mode == MIP_NONE { 0 } else { s.mip_mode };
    let var = s.gloss_variance_scale;
    let reducible = |img: &FloatImage| img.width & 1 == 0 && img.width > min_dim && img.height & 1 == 0 && img.height > min_dim;

    let mut variance = if normal {
        let base = ip::keep_channels(&img, 3);
        let blur = ip::blur3(&base, s.clamp_u, s.clamp_v, var * 0.05);
        Some((base, blur))
    } else {
        None
    };

    for k in 0..mip_base {
        if !reducible(&img) {
            return Err(DataError::Invalid(format!("Failed to reach mipBase {mip_base} for image '{label}'")));
        }
        img = ip::downsample(&img, filter_mode)?;
        if let Some((base, _)) = variance.take() {
            variance = Some(next_variance(&base, s, k, var));
        }
    }

    let mut levels = Vec::new();
    let mut level = mip_base;
    loop {
        let next = if s.mip_mode != MIP_NONE && reducible(&img) { Some(ip::downsample(&img, s.mip_mode)?) } else { None };
        if s.semantic == Semantic::Color {
            ip::linear_to_srgb(&mut img);
        } else if let Some((_, blur)) = &variance {
            ip::apply_normal_variance(&mut img, blur);
        }
        let mut packed = match s.semantic {
            Semantic::HdrColor => ip::to_half4(&img),
            Semantic::Lut => ip::to_r10g10b10a2(&img),
            _ => ip::to_unorm8(&img),
        };
        if compress {
            packed = compress_level(&packed, dxgi, alpha_type, ispc)?;
        }
        levels.push(packed);
        let Some(next) = next else { break };
        img = next;
        if let Some((base, _)) = variance.take() {
            variance = Some(next_variance(&base, s, level, var));
        }
        level += 1;
    }
    Ok(levels)
}

/// 0x140407E90: box-downsample the unblurred average normals and blur them with
/// `w = (0.05 - clamp01(level/6) × 0.045) × glossVarianceScale`.
fn next_variance(base: &FloatImage, s: &ImageConversionSettings, level: u32, var: f32) -> (FloatImage, FloatImage) {
    let mut t = level as f32 / 6.0;
    t = if 1.0 > t {
        if 0.0 > t { 0.0 } else { t }
    } else {
        1.0
    };
    let b = ip::box2(base);
    let w = (0.05 - t * 0.045) * var;
    let blur = ip::blur3(&b, s.clamp_u, s.clamp_v, w);
    (b, blur)
}

/// The `bpp` field of a block-compressed level: 4 for BC1 and BC4, else 8.
pub fn bits_per_pixel(dxgi: u32) -> u32 {
    if matches!(dxgi, 71 | 72 | 80) { 4 } else { 8 }
}

/// Block compression as APE does it (0x1404089A0): BC4/BC5 with the linked LDXT encoder, the rest with ISPC.
fn compress_level(src: &PackedLevel, dxgi: u32, alpha_type: u32, ispc: &dyn IspcCompressor) -> DataResult<PackedLevel> {
    let (w, h) = (src.width, src.height);
    if w & 3 != 0 || h & 3 != 0 {
        return Err(DataError::Invalid("(width % 4 == 0 && height % 4 == 0)".into()));
    }
    let bpp = bits_per_pixel(dxgi);
    let bw = w >> 2;
    let mut dst = vec![0u8; w * h * bpp as usize / 8];
    let s = &src.data;
    match dxgi {
        80 => dst.par_chunks_mut(8).enumerate().for_each(|(b, out)| {
            let (bx, by) = (b % bw, b / bw);
            // A 1-channel source; values go to the "alpha" lane.
            let px: [u8; 16] = std::array::from_fn(|i| s[(4 * by + i / 4) * w + 4 * bx + i % 4]);
            ldxt::encode_bc4(&px, out);
        }),
        83 => dst.par_chunks_mut(16).enumerate().for_each(|(b, out)| {
            let (bx, by) = (b % bw, b / bw);
            let at = |i: usize| 2 * ((4 * by + i / 4) * w + 4 * bx + i % 4);
            let r: [u8; 16] = std::array::from_fn(|i| s[at(i)]);
            let g: [u8; 16] = std::array::from_fn(|i| s[at(i) + 1]);
            ldxt::encode_bc5(&r, &g, out);
        }),
        _ => {
            let format = match dxgi {
                71 | 72 => IspcFormat::Bc1,
                77 | 78 => IspcFormat::Bc3,
                95 => IspcFormat::Bc6h,
                98 | 99 if alpha_type != 0 => IspcFormat::Bc7AlphaFast,
                98 | 99 => IspcFormat::Bc7Fast,
                _ => return Err(DataError::Unsupported(format!("DXGI format {dxgi} is not a supported compressed format."))),
            };
            ispc.compress(format, s, w, h, (src.bits_per_pixel / 8) as usize, &mut dst)?;
        }
    }
    Ok(PackedLevel { width: w, height: h, bits_per_pixel: bpp, data: dst })
}

fn write_payload(dxgi: u32, alpha_type: u32, levels: &[PackedLevel]) -> Vec<u8> {
    let size = 12 + levels.iter().map(|l| 12 + l.data.len()).sum::<usize>();
    let mut o = Vec::with_capacity(size);
    for v in [dxgi, alpha_type, levels.len() as u32] {
        o.extend_from_slice(&v.to_le_bytes());
    }
    for l in levels {
        for v in [l.width as u32, l.height as u32, l.bits_per_pixel] {
            o.extend_from_slice(&v.to_le_bytes());
        }
        o.extend_from_slice(&l.data);
    }
    o
}

/// An [`IspcCompressor`] that fails: for machines without the install's DLL loaded. Images that need BC1, BC3, BC6H or
/// BC7 then don't convert (APE's cache or the stale fallback still serve them).
#[derive(Debug, Default, Clone, Copy)]
pub struct NoIspc;

impl IspcCompressor for NoIspc {
    fn compress(&self, format: IspcFormat, _: &[u8], _: usize, _: usize, _: usize, _: &mut [u8]) -> DataResult<()> {
        Err(DataError::Unsupported(format!("{format:?} compression needs the install's ispc_texcomp64r.dll.")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_data_82_cube_face_paths() {
        assert_eq!(cube_face_path("sky_ft_x_ft.tif", 3).as_deref(), Some("sky_rt_x_ft.tif"));
        assert_eq!(cube_face_path("sky.tif", 1), None);
    }

    #[test]
    fn ap_data_77_uncompressed_scalar_chain() -> DataResult<()> {
        let img = FloatImage { width: 4, height: 2, channels: 4, data: vec![1.0; 32] };
        let s = ImageConversionSettings { semantic: Semantic::Scalar, compression: UNCOMPRESSED, ..Default::default() };
        let p = convert_image(img, &s, 0, "t", &NoIspc)?;
        // R8, alphaType 0, 3 levels: 4x2, 2x1, 1x1 (stops when a side is odd or 1).
        assert_eq!(&p[..12], &[61, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0]);
        assert_eq!(p.len(), 12 + (12 + 8) + (12 + 2));
        Ok(())
    }

    #[test]
    fn ap_data_79_compressed_needs_power_of_two_and_the_dll() {
        let img = FloatImage { width: 12, height: 4, channels: 4, data: vec![0.5; 12 * 4 * 4] };
        assert!(convert_image(img.clone(), &ImageConversionSettings::default(), 0, "t", &NoIspc).is_err());
        let none = ImageConversionSettings { mip_mode: MIP_NONE, ..Default::default() };
        assert!(matches!(convert_image(img, &none, 0, "t", &NoIspc), Err(DataError::Unsupported(_))));
    }

    /// A scanline OpenEXR file, half RGBA, no compression (the Shots check's fixture).
    fn uncompressed_exr(width: usize, planes: [&[f32]; 4]) -> Vec<u8> {
        let mut w: Vec<u8> = vec![0x76, 0x2F, 0x31, 0x01, 2, 0, 0, 0];
        let ints = |v: &[i32]| v.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<u8>>();
        let attr = |w: &mut Vec<u8>, name: &str, ty: &str, value: &[u8]| {
            w.extend_from_slice(name.as_bytes());
            w.push(0);
            w.extend_from_slice(ty.as_bytes());
            w.push(0);
            w.extend_from_slice(&(value.len() as i32).to_le_bytes());
            w.extend_from_slice(value);
        };
        let mut channels = Vec::new();
        for c in ["A", "B", "G", "R"] {
            channels.extend_from_slice(c.as_bytes());
            channels.push(0);
            channels.extend(ints(&[1, 0, 1, 1]));
        }
        channels.push(0);
        let last = width as i32 - 1;
        attr(&mut w, "channels", "chlist", &channels);
        attr(&mut w, "compression", "compression", &[0]);
        attr(&mut w, "dataWindow", "box2i", &ints(&[0, 0, last, 0]));
        attr(&mut w, "displayWindow", "box2i", &ints(&[0, 0, last, 0]));
        attr(&mut w, "lineOrder", "lineOrder", &[0]);
        attr(&mut w, "pixelAspectRatio", "float", &1f32.to_le_bytes());
        attr(&mut w, "screenWindowCenter", "v2f", &[0; 8]);
        attr(&mut w, "screenWindowWidth", "float", &1f32.to_le_bytes());
        w.push(0);
        let line = width * 4 * 2;
        let first = w.len() as u64 + 8;
        w.extend_from_slice(&first.to_le_bytes());
        w.extend_from_slice(&0i32.to_le_bytes());
        w.extend_from_slice(&(line as i32).to_le_bytes());
        for plane in [planes[3], planes[2], planes[1], planes[0]] {
            for v in plane {
                w.extend_from_slice(&half::f16::from_f32(*v).to_bits().to_le_bytes());
            }
        }
        w
    }

    #[test]
    fn ap_shots_69_exr_decodes_like_openexr() -> DataResult<()> {
        let dir = tempfile::tempdir().map_err(|e| DataError::io("tempdir", e))?;
        // A PNG named .exr isn't an OpenEXR file (checked before the DLL is needed).
        let fake = dir.path().join("apex_exr_png.exr");
        std::fs::write(&fake, b"\x89PNG\r\n\x1a\n0000").map_err(|e| DataError::io(&fake, e))?;
        assert!(load_exr_rgba8(&fake).err().is_some_and(|e| e.to_string().starts_with("Not an OpenEXR file")));
        // The rest reads through the install's OpenEXR DLL, so it needs the install (read only).
        let Some(root) = std::env::var_os("APEX_TEST_BO3") else { return Ok(()) };
        set_install_root(Path::new(&root));
        let exr = dir.path().join("apex_exr_hdr.exr");
        let (r, g, b, a) = ([0.5, 4.0, -1.0, f32::NAN], [0.25, 1.0, 0.0, 0.0], [0.75, 2.0, 0.0, 0.0], [0.25, 1.0, 1.0, 1.0]);
        std::fs::write(&exr, uncompressed_exr(4, [&r, &g, &b, &a])).map_err(|e| DataError::io(&exr, e))?;
        let (w, h, rgba) = load_exr_rgba8(&exr)?;
        assert_eq!((w, h), (4, 1));
        // Red as stored, 0..1 to 0..255, HDR clipped to white, negative and NaN black; G, B, A from their own channels.
        assert_eq!([rgba[0], rgba[4], rgba[8], rgba[12]], [128, 255, 0, 0]);
        assert_eq!([rgba[1], rgba[2], rgba[3]], [64, 191, 64]);
        // The converter's floats: v <= 0 is 0, NaN stays.
        let img = load_source(&exr)?;
        assert_eq!(&img.data[..4], &[0.5, 0.25, 0.75, 0.25]);
        assert_eq!(img.data[8], 0.0);
        assert!(img.data[12].is_nan());
        Ok(())
    }

    #[test]
    fn ap_data_73_payload_and_cache_name() -> DataResult<()> {
        let img = FloatImage { width: 2, height: 2, channels: 4, data: vec![1.0; 16] };
        let s = ImageConversionSettings { compression: UNCOMPRESSED, mip_mode: MIP_NONE, ..Default::default() };
        let p = convert_image(img, &s, 0, "t", &NoIspc)?;
        // RGBA8_SRGB, opaque, one 2x2 level of 32 bpp.
        let words: Vec<u32> = p[..24].chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        assert_eq!(words, vec![29, 0, 1, 2, 2, 32]);
        assert_eq!(p.len(), 24 + 16);
        let dir = tempfile::tempdir().map_err(|e| DataError::io("tempdir", e))?;
        let src = dir.path().join("Rock_c.TIF");
        std::fs::write(&src, b"file bytes").map_err(|e| DataError::io(&src, e))?;
        let rel = cache_relative_path(&Signatures::in_memory(), &src, &s, 3)?;
        assert_eq!(rel, Path::new("Texture_color_uncomp_mipNone").join("Rock_c.TIF_3_cfdc4dadea095a3ff86adfe8ea0827b8.lz4"));
        Ok(())
    }
}

