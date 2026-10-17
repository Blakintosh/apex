//! AP-DATA-76: source images decode exactly as 0.4.4 does (WIC for TIFF/PNG, the install's OpenEXR for EXR), including the
//! formats the pure-Rust decoder used to refuse. The fixtures are built here in a temp dir: TIFFs with WIC's encoder or
//! written by hand (what WIC's encoder won't write), EXRs with the `exr` crate (those need `APEX_TEST_BO3` for the
//! install's `openexr64r.dll`, read only).
//!
//! With `APEX_IMAGE_FIXTURES=<dir>` the fixtures are kept there with a `<name>.rs.f32` of what Rust decoded (i32 width,
//! i32 height, floats: the oracle's `decode` format), so the C# `decode` mode can be run over them and compared byte for byte.

#![cfg(windows)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, reason = "a test fails by panicking")]
#![allow(clippy::print_stderr, reason = "skips and the fixture notes are the point")]
#![allow(unsafe_code, reason = "WIC encoding goes through COM")]

use std::path::{Path, PathBuf};

use ap_render_data::conversion::images::{FloatImage, load_source, set_install_root};
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory1, GUID_ContainerFormatTiff, GUID_WICPixelFormat32bppCMYK, GUID_WICPixelFormat48bppRGB,
    GUID_WICPixelFormat64bppCMYK, GUID_WICPixelFormat64bppRGBA, IWICImagingFactory, WICBitmapEncoderNoCache,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::core::{GUID, PCWSTR};

const S: f32 = 1.0 / 65535.0;

fn out_dir() -> (PathBuf, Option<tempfile::TempDir>) {
    match std::env::var_os("APEX_IMAGE_FIXTURES") {
        Some(d) => {
            std::fs::create_dir_all(&d).expect("fixture dir");
            (PathBuf::from(d), None)
        }
        None => {
            let t = tempfile::tempdir().expect("temp dir");
            (t.path().to_path_buf(), Some(t))
        }
    }
}

/// Writes a one-frame TIFF with WIC; `None` when the encoder wants a different pixel format for `format`.
fn encode_tiff(path: &Path, format: GUID, w: u32, h: u32, stride: u32, pixels: &[u8]) -> Option<()> {
    // SAFETY: COM calls with buffers sized by the caller; the encoder is committed before it drops.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory1, None, CLSCTX_INPROC_SERVER).expect("WIC factory");
        let stream = factory.CreateStream().expect("stream");
        let wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
        stream.InitializeFromFilename(PCWSTR(wide.as_ptr()), GENERIC_WRITE.0).expect("stream file");
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatTiff, std::ptr::null()).expect("encoder");
        encoder.Initialize(&stream, WICBitmapEncoderNoCache).expect("encoder init");
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut()).expect("frame");
        let frame = frame.expect("frame");
        frame.Initialize(None).expect("frame init");
        frame.SetSize(w, h).expect("size");
        let mut got = format;
        frame.SetPixelFormat(&mut got).expect("pixel format");
        if got != format {
            return None;
        }
        frame.WritePixels(h, stride, pixels).expect("write pixels");
        frame.Commit().expect("frame commit");
        encoder.Commit().expect("encoder commit");
    }
    Some(())
}

fn u16s(v: &[u16]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn f32s(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn f16s(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| half::f16::from_f32(*x).to_bits().to_le_bytes()).collect()
}

fn dump(dir: &Path, name: &str, img: &FloatImage) {
    if std::env::var_os("APEX_IMAGE_FIXTURES").is_none() {
        return;
    }
    let mut b = Vec::new();
    b.extend_from_slice(&(img.width as i32).to_le_bytes());
    b.extend_from_slice(&(img.height as i32).to_le_bytes());
    b.extend(img.data.iter().flat_map(|f| f.to_le_bytes()));
    std::fs::write(dir.join(format!("{name}.rs.f32")), b).expect("dump");
}

fn tiff(dir: &Path, name: &str, format: GUID, w: u32, h: u32, bytes_per_px: u32, pixels: &[u8]) -> Option<FloatImage> {
    let path = dir.join(format!("{name}.tif"));
    if encode_tiff(&path, format, w, h, w * bytes_per_px, pixels).is_none() {
        eprintln!("{name}: the WIC TIFF encoder doesn't take this format; skipped");
        return None;
    }
    let img = load_source(&path).unwrap_or_else(|e| panic!("{name} must decode: {e}"));
    assert_eq!((img.width, img.height, img.channels), (w as usize, h as usize, 4), "{name}");
    dump(dir, name, &img);
    Some(img)
}

fn close(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol
}

/// A minimal uncompressed, chunky, little-endian, one-row TIFF: `spp` samples of `bits` bits, `format` the SampleFormat
/// (1 unsigned, 3 float), `extra` the ExtraSamples value (0 none), `ycbcr` for the YCbCr subsampling tags.
struct RawTiff<'a> {
    photometric: u16,
    width: u32,
    spp: u16,
    bits: u16,
    format: u16,
    extra: u16,
    ycbcr: bool,
    pixels: &'a [u8],
}

impl RawTiff<'_> {
    fn bytes(&self) -> Vec<u8> {
        let spp = u32::from(self.spp);
        // (tag, type, count, value); type 3 = SHORT, 4 = LONG.
        let mut tags: Vec<(u16, u16, u32, u32)> = vec![
            (256, 4, 1, self.width),
            (257, 4, 1, 1),
            (258, 3, spp, 0),
            (259, 3, 1, 1),
            (262, 3, 1, u32::from(self.photometric)),
            (273, 4, 1, 0),
            (277, 3, 1, spp),
            (278, 4, 1, 1),
            (279, 4, 1, self.pixels.len() as u32),
            (284, 3, 1, 1),
            (339, 3, spp, 0),
        ];
        if self.extra != 0 {
            tags.push((338, 3, 1, u32::from(self.extra)));
        }
        if self.ycbcr {
            tags.push((530, 3, 2, 1 | (1 << 16)));
            tags.push((531, 3, 1, 1));
        }
        tags.sort_by_key(|t| t.0);
        let ifd_len = 2 + tags.len() * 12 + 4;
        let bits_at = 8 + ifd_len;
        let n = spp.max(3) as usize;
        let fmt_at = bits_at + 2 * n;
        let data_at = fmt_at + 2 * n;
        let mut b = vec![b'I', b'I', 42, 0, 8, 0, 0, 0];
        b.extend_from_slice(&(tags.len() as u16).to_le_bytes());
        for (tag, ty, count, value) in &tags {
            let v = match *tag {
                258 if spp > 2 => bits_at as u32,
                339 if spp > 2 => fmt_at as u32,
                273 => data_at as u32,
                _ => *value,
            };
            b.extend_from_slice(&tag.to_le_bytes());
            b.extend_from_slice(&ty.to_le_bytes());
            b.extend_from_slice(&count.to_le_bytes());
            let single = *ty == 3 && *count == 1;
            let (bits_or_format_inline, bf_value) = match *tag {
                258 if spp <= 2 => (true, u32::from(self.bits) | (u32::from(self.bits) << 16)),
                339 if spp <= 2 => (true, u32::from(self.format) | (u32::from(self.format) << 16)),
                _ => (false, 0),
            };
            if bits_or_format_inline {
                b.extend_from_slice(&bf_value.to_le_bytes());
            } else if single {
                b.extend_from_slice(&(v as u16).to_le_bytes());
                b.extend_from_slice(&[0, 0]);
            } else {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        b.extend_from_slice(&[0; 4]);
        for _ in 0..spp.max(3) {
            b.extend_from_slice(&self.bits.to_le_bytes());
        }
        for _ in 0..spp.max(3) {
            b.extend_from_slice(&self.format.to_le_bytes());
        }
        b.extend_from_slice(self.pixels);
        b
    }
}

fn raw_case(dir: &Path, name: &str, t: &RawTiff<'_>) -> Option<FloatImage> {
    let path = dir.join(format!("{name}.tif"));
    std::fs::write(&path, t.bytes()).expect("write tiff");
    match load_source(&path) {
        Ok(img) => {
            assert_eq!(img.channels, 4);
            dump(dir, name, &img);
            Some(img)
        }
        Err(e) => {
            // WIC itself may not read the layout; that is then 0.4.4's refusal too (the oracle shows the same error).
            eprintln!("{name}: {e}");
            if std::env::var_os("APEX_IMAGE_FIXTURES").is_some() {
                std::fs::write(dir.join(format!("{name}.rs.err")), e.to_string()).expect("err");
            }
            None
        }
    }
}

fn rgb8(photometric: u16, pixels: &[u8], ycbcr: bool) -> RawTiff<'_> {
    RawTiff { photometric, width: (pixels.len() / 3) as u32, spp: 3, bits: 8, format: 1, extra: 0, ycbcr, pixels }
}

#[test]
fn ap_data_76_rgba16_straight_is_u16_over_65535() {
    let (dir, _t) = out_dir();
    let px: Vec<u16> = vec![0, 1000, 65535, 65535, 32768, 40000, 1, 30000, 65535, 0, 12345, 0, 7, 8, 9, 10];
    let img = tiff(&dir, "rgba16", GUID_WICPixelFormat64bppRGBA, 4, 1, 8, &u16s(&px)).expect("64bppRGBA TIFF");
    for (g, e) in img.data.iter().zip(&px) {
        assert_eq!(*g, f32::from(*e) * S);
    }
}

#[test]
fn ap_data_76_premultiplied_16bit_is_unpremultiplied_by_wic() {
    let (dir, _t) = out_dir();
    // Opaque texels are unchanged; a partly transparent one comes back divided by its alpha.
    let px: Vec<u16> = vec![1000, 2000, 3000, 65535, 20000, 10000, 30000, 40000, 100, 200, 300, 0];
    let bytes = u16s(&px);
    let t = RawTiff { photometric: 2, width: 3, spp: 4, bits: 16, format: 1, extra: 1, ycbcr: false, pixels: &bytes };
    let img = raw_case(&dir, "prgba16", &t).expect("16-bit associated-alpha TIFF must decode");
    for (g, e) in img.data.iter().zip(&px).take(3) {
        assert!(close(*g, f32::from(*e) * S, S), "opaque texel kept");
    }
    assert_eq!(img.data[3], 1.0);
    let a = 40000.0 / 65535.0;
    for c in 0..3 {
        let want = (f32::from(px[4 + c]) * S / a).min(1.0);
        assert!(close(img.data[4 + c], want, 3.0 * S), "channel {c}: {} vs {want}", img.data[4 + c]);
    }
    assert!(close(img.data[7], 40000.0 * S, S));
}

#[test]
fn ap_data_76_float_tiffs_decode_as_wic_gives_them() {
    let (dir, _t) = out_dir();
    // Straight float RGBA is copied as it is: HDR values and negatives survive.
    let px = [0.0f32, 0.5, 2.0, 0.25, -1.0, 100.0, 0.001, 1.0];
    let bytes = f32s(&px);
    let t = RawTiff { photometric: 2, width: 2, spp: 4, bits: 32, format: 3, extra: 2, ycbcr: false, pixels: &bytes };
    let img = raw_case(&dir, "rgbaf", &t).expect("float RGBA TIFF must decode");
    assert_eq!(img.data, px);
    // Associated (premultiplied) float alpha: opaque texels unchanged, alpha kept.
    let px = [0.25f32, 0.5, 0.75, 1.0, 0.1, 0.2, 0.3, 0.5];
    let bytes = f32s(&px);
    let t = RawTiff { photometric: 2, width: 2, spp: 4, bits: 32, format: 3, extra: 1, ycbcr: false, pixels: &bytes };
    let img = raw_case(&dir, "prgbaf", &t).expect("float premultiplied TIFF must decode");
    assert_eq!(&img.data[..4], &px[..4]);
    assert_eq!(img.data[7], 0.5);
    // Grey float.
    let grey = [0.0f32, 0.5, 4.0];
    let bytes = f32s(&grey);
    let t = RawTiff { photometric: 1, width: 3, spp: 1, bits: 32, format: 3, extra: 0, ycbcr: false, pixels: &bytes };
    let img = raw_case(&dir, "greyf", &t).expect("float grey TIFF must decode");
    for (i, g) in grey.iter().enumerate() {
        assert_eq!(&img.data[i * 4..i * 4 + 4], &[*g, *g, *g, 1.0]);
    }
}

#[test]
fn ap_data_76_half_float_tiff_decodes() {
    let (dir, _t) = out_dir();
    let px = [0.25f32, 0.5, 0.75, 1.0, 1.5, 0.0, 0.125, 0.5];
    let bytes = f16s(&px);
    let t = RawTiff { photometric: 2, width: 2, spp: 4, bits: 16, format: 3, extra: 2, ycbcr: false, pixels: &bytes };
    // If WIC refuses a half TIFF the oracle shows the same of 0.4.4 (and a `.rs.err` is left beside it).
    if let Some(img) = raw_case(&dir, "rgbah", &t) {
        // Half is linear light to WIC, which gamma-encodes colour on the way to 64bppRGBA. Whether it also encodes alpha
        // depends on the installed WIC (10.0.26100.9711 does, as the C# oracle shows byte for byte; an earlier build
        // left alpha linear), so alpha may be either; the C# loader makes the same calls and so gets the same answer.
        let srgb = |l: f32| if l <= 0.003_130_8 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
        for (i, (g, e)) in img.data.iter().zip(&px).enumerate() {
            let e = e.clamp(0.0, 1.0);
            if i % 4 == 3 {
                assert!(close(*g, e, 0.004) || close(*g, srgb(e), 0.004), "alpha {g} vs {e} (linear) or {} (encoded)", srgb(e));
            } else {
                assert!(close(*g, srgb(e), 0.004), "{g} vs {} ({e})", srgb(e));
            }
        }
    }
}

#[test]
fn ap_data_76_rgb48_has_opaque_alpha() {
    let (dir, _t) = out_dir();
    let px: Vec<u16> = vec![65535, 0, 300, 1, 2, 3];
    let img = tiff(&dir, "rgb48", GUID_WICPixelFormat48bppRGB, 2, 1, 6, &u16s(&px)).expect("48bppRGB TIFF");
    assert_eq!(img.data[0], 1.0);
    assert_eq!(img.data[2], 300.0 * S);
    assert_eq!(img.data[3], 1.0);
    assert_eq!(img.data[7], 1.0);
}

#[test]
fn ap_data_76_cmyk_converts_through_wic() {
    let (dir, _t) = out_dir();
    // No ink is white, full black ink is black.
    let px8: Vec<u8> = vec![0, 0, 0, 0, 0, 0, 0, 255, 255, 0, 0, 0];
    let img = tiff(&dir, "cmyk8", GUID_WICPixelFormat32bppCMYK, 3, 1, 4, &px8).expect("32bppCMYK TIFF");
    eprintln!("cmyk8 -> {:?}", &img.data);
    assert!(img.data[0] > 0.9 && img.data[1] > 0.9 && img.data[2] > 0.9, "white");
    assert!(img.data[4] < 0.1 && img.data[5] < 0.1 && img.data[6] < 0.1, "black");
    assert!(img.data[8] < img.data[9], "cyan has less red than green");
    assert!(img.data.chunks(4).all(|p| p[3] == 1.0), "CMYK is opaque");
    let px16: Vec<u16> = vec![0, 0, 0, 0, 0, 0, 0, 65535];
    if let Some(img) = tiff(&dir, "cmyk16", GUID_WICPixelFormat64bppCMYK, 2, 1, 8, &u16s(&px16)) {
        eprintln!("cmyk16 -> {:?}", &img.data);
        assert!(img.data[0] > 0.9);
        assert!(img.data[4] < 0.1);
    }
}

#[test]
fn ap_data_76_ycbcr_and_lab_tiffs_decode_through_wic() {
    let (dir, _t) = out_dir();
    // YCbCr: neutral chroma is grey, and Y = 255 is white, Y = 0 black.
    if let Some(img) = raw_case(&dir, "ycbcr", &rgb8(6, &[255, 128, 128, 0, 128, 128, 128, 128, 128], true)) {
        assert!(img.data[0] > 0.97 && img.data[4] < 0.03, "white and black");
        assert!(close(img.data[8], 0.5, 0.03) && close(img.data[9], 0.5, 0.03) && img.data[11] == 1.0, "mid grey");
    }
    // CIELAB (8-bit): L = 255, a = b = 0 is white.
    if let Some(img) = raw_case(&dir, "lab", &rgb8(8, &[255, 0, 0, 0, 0, 0], false)) {
        eprintln!("lab -> {:?}", &img.data);
        assert!(img.data[0] > 0.9 && close(img.data[0], img.data[1], 0.05), "L=100 is near white, neutral");
        assert!(img.data[4] < 0.1, "L=0 is near black");
    }
}

#[test]
fn ap_data_76_png_and_tiff_by_content() {
    let (dir, _t) = out_dir();
    // The loader hands the file to WIC, which picks the decoder by content: a TIFF named .png decodes.
    let px: Vec<u16> = vec![1, 2, 3, 65535];
    let src = tiff(&dir, "named", GUID_WICPixelFormat64bppRGBA, 1, 1, 8, &u16s(&px)).expect("tiff");
    std::fs::copy(dir.join("named.tif"), dir.join("named_as_png.png")).expect("copy");
    let again = load_source(&dir.join("named_as_png.png")).expect("decodes by content");
    assert_eq!(again.data, src.data);
}

fn install() -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("APEX_TEST_BO3")?);
    root.join("bin").join("openexr64r.dll").is_file().then_some(root)
}

fn write_exr(path: &Path, size: (usize, usize), channels: &[(&str, Vec<f32>)]) {
    use exr::prelude::*;
    let list: smallvec::SmallVec<[AnyChannel<FlatSamples>; 4]> = channels
        .iter()
        .map(|(n, v)| AnyChannel::new(*n, FlatSamples::F16(v.iter().map(|f| half::f16::from_f32(*f)).collect())))
        .collect();
    let layer = Layer::new(size, LayerAttributes::named(""), Encoding::UNCOMPRESSED, AnyChannels::sort(list));
    Image::from_layer(layer).write().to_file(path).expect("write exr");
}

#[test]
fn ap_data_76_exr_goes_through_the_installs_openexr() {
    let Some(root) = install() else {
        eprintln!("APEX_TEST_BO3 not set (or no openexr64r.dll); skipped");
        return;
    };
    set_install_root(&root);
    let (dir, _t) = out_dir();
    // RGB without alpha: alpha 1; negatives clamp to 0.
    let p = dir.join("rgb.exr");
    write_exr(&p, (2, 1), &[("B", vec![0.25, 0.5]), ("G", vec![0.5, -3.0]), ("R", vec![1.0, 2.0])]);
    let img = load_source(&p).expect("rgb exr");
    assert_eq!(img.data, [1.0, 0.5, 0.25, 1.0, 2.0, 0.0, 0.5, 1.0]);
    dump(&dir, "rgb_exr", &img);
    // Luminance only (Y), and luminance with chroma (Y, RY, BY): whatever OpenEXR makes of them.
    let p = dir.join("y.exr");
    write_exr(&p, (2, 1), &[("Y", vec![0.5, 0.25])]);
    match load_source(&p) {
        Ok(img) => {
            dump(&dir, "y_exr", &img);
            assert!(close(img.data[0], 0.5, 0.01) && close(img.data[1], 0.5, 0.01) && close(img.data[2], 0.5, 0.01) && img.data[3] == 1.0);
        }
        Err(e) => eprintln!("y.exr: {e} (OpenEXR itself refused this layout)"),
    }
    let p = dir.join("yc.exr");
    write_exr(&p, (2, 2), &[("BY", vec![0.0; 4]), ("RY", vec![0.0; 4]), ("Y", vec![0.5, 0.25, 0.5, 0.25])]);
    match load_source(&p) {
        Ok(img) => {
            dump(&dir, "yc_exr", &img);
            assert!(close(img.data[0], img.data[1], 0.02) && img.data[3] == 1.0, "neutral chroma: grey");
        }
        Err(e) => eprintln!("yc.exr: {e} (OpenEXR itself refused this layout)"),
    }
    // A damaged file is an error, not a crash, and the next read still works.
    let p = dir.join("bad.exr");
    let good = std::fs::read(dir.join("rgb.exr")).expect("read");
    std::fs::write(&p, &good[..good.len() / 2]).expect("write");
    assert!(load_source(&p).is_err(), "truncated EXR");
    std::fs::write(dir.join("notexr.exr"), b"nope nope").expect("write");
    assert!(load_source(&dir.join("notexr.exr")).is_err());
    assert_eq!(load_source(&dir.join("rgb.exr")).expect("still reads").data[0], 1.0);
}
