//! `.tif`, `.tiff` and `.png` sources through WIC, the way C# `SourceImageLoader.LoadWic` (and APE, 0x140405900) does:
//! `CreateDecoderFromFilename` (read, cache on demand), frame 0, at most 4096 per side, then `WICConvertBitmapSource`
//! to 128bppRGBAFloat for the float formats (32bppGrayFloat, 128bppRGBAFloat, 128bppPRGBAFloat, 128bppRGBFloat and
//! {E3FED78F-E8DB-4ACF-84C1-E97F6136B327}) and to 64bppRGBA for everything else, which is scaled by `(float)u16 ×
//! (1/65535f)`. WIC does every conversion (CMYK, YCbCr, Lab, premultiplied alpha, half floats), so no format is refused
//! that 0.4.4 accepts.
#![allow(
    unsafe_code,
    reason = "the FFI boundary to Windows Imaging Component; every unsafe block carries a SAFETY comment"
)]

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory1, IWICBitmapSource, IWICImagingFactory, WICConvertBitmapSource, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::core::{GUID, Interface, PCWSTR};

use super::MAX_DIMENSION;
use super::processing::FloatImage;
use crate::io::{DataError, DataResult};

const FMT_64BPP_RGBA: GUID = GUID::from_u128(0x6fddc324_4e03_4bfe_b185_3d77768dc916);
const FMT_128BPP_RGBA_FLOAT: GUID = GUID::from_u128(0x6fddc324_4e03_4bfe_b185_3d77768dc919);
const FLOAT_SOURCE_FORMATS: [GUID; 5] = [
    GUID::from_u128(0x6fddc324_4e03_4bfe_b185_3d77768dc911), // 32bppGrayFloat
    GUID::from_u128(0xe3fed78f_e8db_4acf_84c1_e97f6136b327),
    GUID::from_u128(0x6fddc324_4e03_4bfe_b185_3d77768dc919), // 128bppRGBAFloat
    GUID::from_u128(0x6fddc324_4e03_4bfe_b185_3d77768dc91a), // 128bppPRGBAFloat
    GUID::from_u128(0x6fddc324_4e03_4bfe_b185_3d77768dc91b), // 128bppRGBFloat
];

fn wic_err(what: &str, path: &Path, e: &windows::core::Error) -> DataError {
    DataError::Invalid(format!("WIC {what} failed (0x{:08X}) for '{}'.", e.code().0 as u32, path.display()))
}

/// Uninitialises COM when `load` ends, if this call initialised it.
struct ComScope(bool);

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx of the same thread in `load`.
            unsafe { CoUninitialize() };
        }
    }
}

/// Decodes `path` as `LoadWic` does.
pub fn load(path: &Path) -> DataResult<FloatImage> {
    // SAFETY: plain COM initialisation; the scope below balances it. RPC_E_CHANGED_MODE (an STA thread) is fine too.
    let _com = ComScope(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: every call below passes valid pointers/buffers sized as WIC documents; the interfaces drop (Release)
    // before `_com` does.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory1, None, CLSCTX_INPROC_SERVER).map_err(|e| wic_err("CoCreateInstance", path, &e))?;
        let decoder = factory
            .CreateDecoderFromFilename(PCWSTR(name.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
            .map_err(|e| wic_err("CreateDecoderFromFilename", path, &e))?;
        let frame = decoder.GetFrame(0).map_err(|e| wic_err("GetFrame", path, &e))?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h).map_err(|e| wic_err("GetSize", path, &e))?;
        if w as usize > MAX_DIMENSION || h as usize > MAX_DIMENSION {
            return Err(DataError::Invalid(format!("Image size ({w},{h}) exceeds the limit of {MAX_DIMENSION}: '{}'.", path.display())));
        }
        let src = frame.GetPixelFormat().map_err(|e| wic_err("GetPixelFormat", path, &e))?;
        let is_float = FLOAT_SOURCE_FORMATS.contains(&src);
        let frame_source: IWICBitmapSource = frame.cast().map_err(|e| wic_err("QueryInterface", path, &e))?;
        let converted = WICConvertBitmapSource(if is_float { &FMT_128BPP_RGBA_FLOAT } else { &FMT_64BPP_RGBA }, &frame_source)
            .map_err(|e| wic_err("WICConvertBitmapSource", path, &e))?;

        let bytes_per_pixel = if is_float { 16usize } else { 8 };
        let (width, height) = (w as usize, h as usize);
        let stride = width * bytes_per_pixel;
        let mut raw = vec![0u8; stride * height];
        converted.CopyPixels(std::ptr::null(), stride as u32, &mut raw).map_err(|e| wic_err("CopyPixels", path, &e))?;
        let data: Vec<f32> = if is_float {
            raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
        } else {
            const SCALE: f32 = 1.0 / 65535.0; // 0x37800080
            raw.chunks_exact(2).map(|b| f32::from(u16::from_le_bytes([b[0], b[1]])) * SCALE).collect()
        };
        Ok(FloatImage { width, height, channels: 4, data })
    }
}
