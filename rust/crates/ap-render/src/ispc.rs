//! Intel's ISPC texture compressor as APE uses it: `ispc_texcomp64r.dll` from the install's `bin` folder (C#
//! `NativeLibs.GetIspc`, `BlockCompression.Compress`), behind the data layer's [`IspcCompressor`]. The output depends on
//! that exact build, so Apex calls the install's DLL rather than re-implementing it. The DLL is never copied.
//!
//! Like APE, one row of 4x4 blocks is one call (`rgba_surface { ptr = row, width, height = 4, stride }`), BC1 and BC3
//! take no settings, BC6H uses `GetProfile_bc6h_fast`, BC7 `GetProfile_alpha_fast` for images with alpha else
//! `GetProfile_fast`. The profile functions fill a 256-byte buffer, as in the C#.
//!
//! One deliberate difference: the DLL's BC6H and BC7 encoders are not thread-safe (6 runs of the same parallel call give
//! 6 different outputs, in a share of the blocks; serial calls are repeatable), and APE and the C# call them from a
//! parallel_for. Their cache files therefore differ from any other run in those blocks. Here BC6H/BC7 rows run one at a
//! time, so the bytes are repeatable; BC1/BC3 stay parallel.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use ap_render_data::conversion::images::{IspcCompressor, IspcFormat};
use ap_render_data::io::{DataError, DataResult};
use rayon::prelude::*;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{HSTRING, PCSTR, s};

/// The DLL's file name inside `<BO3>\bin`.
pub const DLL_NAME: &str = "ispc_texcomp64r.dll";

/// Why the compressor couldn't load or run.
#[derive(Debug, thiserror::Error)]
pub enum IspcError {
    /// `<bin>\ispc_texcomp64r.dll` isn't there.
    #[error("{} not found", .0.display())]
    Missing(PathBuf),
    /// Windows refused to load the DLL (wrong architecture, a dependency missing from the folder).
    #[error("loading {}: {message}", path.display())]
    Load { path: PathBuf, message: String },
    /// The DLL lacks an export, or the export doesn't resolve (a MTPlugins proxy whose `_orig` DLL is missing forwards to
    /// nothing).
    #[error("{} has no export {export}", path.display())]
    NoExport { path: PathBuf, export: &'static str },
    /// The image doesn't fit the compressor (size not a multiple of 4, buffers too small, an unsupported pixel size).
    #[error("{0}")]
    BadImage(String),
}

impl From<IspcError> for DataError {
    fn from(e: IspcError) -> Self {
        match e {
            IspcError::BadImage(m) => DataError::Invalid(m),
            other => DataError::Unsupported(other.to_string()),
        }
    }
}

/// `rgba_surface` of ispc_texcomp.h.
#[repr(C)]
struct Surface {
    ptr: *const u8,
    width: i32,
    height: i32,
    stride: i32,
}

type Compress = unsafe extern "C" fn(*const Surface, *mut u8);
type CompressWith = unsafe extern "C" fn(*const Surface, *mut u8, *const c_void);
type Profile = unsafe extern "C" fn(*mut c_void);

/// Room for `bc7_enc_settings` / `bc6h_enc_settings`, as the C# reserves (each is well under this).
#[repr(C, align(8))]
struct Settings([u8; 256]);

/// The loaded compressor. Unloads the DLL on drop.
pub struct Ispc {
    module: HMODULE,
    bc1: Compress,
    bc3: Compress,
    bc6h: CompressWith,
    bc7: CompressWith,
    bc6h_fast: Settings,
    bc7_fast: Settings,
    bc7_alpha_fast: Settings,
    /// Serialises BC6H and BC7 calls across threads: those encoders keep global state.
    encoder_lock: std::sync::Mutex<()>,
}

// SAFETY: the entry points are pure functions of their arguments (APE and the C# call them from a parallel_for); the
// settings are written once at load and only read afterwards; the module handle is only used to unload on drop.
unsafe impl Send for Ispc {}
// SAFETY: as above.
unsafe impl Sync for Ispc {}

impl Drop for Ispc {
    fn drop(&mut self) {
        // SAFETY: `module` came from LoadLibraryExW and is released once; no call can be running (`&mut self`).
        unsafe {
            let _ = FreeLibrary(self.module);
        }
    }
}

/// Whether the DLL's encoder for `format` can run on several threads at once.
fn parallel_safe(format: IspcFormat) -> bool {
    matches!(format, IspcFormat::Bc1 | IspcFormat::Bc3)
}

/// An export of `module` as `T`, a function pointer type with the C signature the export has.
fn export<T: Copy>(module: HMODULE, path: &Path, name: &'static str, symbol: PCSTR) -> Result<T, IspcError> {
    debug_assert_eq!(size_of::<T>(), size_of::<usize>());
    // SAFETY: `symbol` is a NUL-terminated literal and the module is loaded.
    let f = unsafe { GetProcAddress(module, symbol) }
        .ok_or_else(|| IspcError::NoExport { path: path.to_path_buf(), export: name })?;
    // SAFETY: `T` is a function pointer type of the same size as `f`, with the export's documented signature.
    Ok(unsafe { std::mem::transmute_copy::<unsafe extern "system" fn() -> isize, T>(&f) })
}

impl Ispc {
    /// Loads `ispc_texcomp64r.dll` from `bin_dir` (`<BO3>\bin`). The load is restricted to that folder (and System32 for
    /// the DLL's own imports), so no other copy on the search path is picked up.
    pub fn load(bin_dir: &Path) -> Result<Ispc, IspcError> {
        let path = bin_dir.join(DLL_NAME);
        if !path.is_file() {
            return Err(IspcError::Missing(path));
        }
        let path = std::path::absolute(&path).unwrap_or(path);
        // SAFETY: loads a DLL by absolute path with the search restricted to its own folder; the module is released
        // in `Drop` (or below on a failed resolve).
        let module = unsafe {
            LoadLibraryExW(
                &HSTRING::from(path.as_os_str()),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .map_err(|e| IspcError::Load { path: path.clone(), message: e.message() })?;
        match Self::resolve(module, &path) {
            Ok(ispc) => Ok(ispc),
            Err(e) => {
                // SAFETY: nothing from the module escaped.
                unsafe {
                    let _ = FreeLibrary(module);
                }
                Err(e)
            }
        }
    }

    fn resolve(module: HMODULE, path: &Path) -> Result<Ispc, IspcError> {
        let profile = |name: &'static str, symbol: PCSTR| -> Result<Settings, IspcError> {
            let f: Profile = export(module, path, name, symbol)?;
            let mut s = Settings([0; 256]);
            // SAFETY: the profile function fills a settings struct; `s` has room for the largest.
            unsafe { f(s.0.as_mut_ptr().cast()) };
            Ok(s)
        };
        Ok(Ispc {
            bc1: export(module, path, "CompressBlocksBC1", s!("CompressBlocksBC1"))?,
            bc3: export(module, path, "CompressBlocksBC3", s!("CompressBlocksBC3"))?,
            bc6h: export(module, path, "CompressBlocksBC6H", s!("CompressBlocksBC6H"))?,
            bc7: export(module, path, "CompressBlocksBC7", s!("CompressBlocksBC7"))?,
            bc6h_fast: profile("GetProfile_bc6h_fast", s!("GetProfile_bc6h_fast"))?,
            bc7_fast: profile("GetProfile_fast", s!("GetProfile_fast"))?,
            bc7_alpha_fast: profile("GetProfile_alpha_fast", s!("GetProfile_alpha_fast"))?,
            encoder_lock: std::sync::Mutex::new(()),
            module,
        })
    }

    /// Compresses `src` (`width x height` texels of `bytes_per_pixel`: 4 for RGBA8, 8 for RGBA16F) into `dst`
    /// (`(width/4) x (height/4)` blocks of 8 bytes for BC1, else 16), one row of blocks per call, rows in parallel.
    pub fn compress_image(
        &self,
        format: IspcFormat,
        src: &[u8],
        width: usize,
        height: usize,
        bytes_per_pixel: usize,
        dst: &mut [u8],
    ) -> Result<(), IspcError> {
        let bad = |m: String| Err(IspcError::BadImage(m));
        if width == 0 || height == 0 || !width.is_multiple_of(4) || !height.is_multiple_of(4) {
            return bad(format!("ISPC: {width}x{height} isn't a positive multiple of 4"));
        }
        if !matches!(bytes_per_pixel, 4 | 8) {
            return bad(format!("ISPC: {bytes_per_pixel} bytes per pixel"));
        }
        let block = if format == IspcFormat::Bc1 { 8 } else { 16 };
        let (bw, bh) = (width / 4, height / 4);
        let stride = width * bytes_per_pixel;
        if i32::try_from(width).is_err() || i32::try_from(stride).is_err() {
            return bad(format!("ISPC: {width} texels per row is too wide"));
        }
        if src.len() < stride * height || dst.len() < bw * bh * block {
            return bad(format!("ISPC: buffers too small for {width}x{height}"));
        }
        // BC1 and BC3 take no settings; the pointer is only passed to the formats that do.
        let settings = match format {
            IspcFormat::Bc6h => &self.bc6h_fast,
            IspcFormat::Bc7AlphaFast => &self.bc7_alpha_fast,
            IspcFormat::Bc7Fast | IspcFormat::Bc1 | IspcFormat::Bc3 => &self.bc7_fast,
        };
        let rows = dst[..bw * bh * block].chunks_mut(bw * block).zip(src.chunks(4 * stride));
        let one_row = |(out, rows): (&mut [u8], &[u8])| {
            let surface = Surface { ptr: rows.as_ptr(), width: width as i32, height: 4, stride: stride as i32 };
            // SAFETY: `rows` is 4 full rows of `stride` bytes inside `src` (length checked above) and `out` is exactly
            // `bw` blocks; the settings are what the DLL's own profile function wrote; the DLL is loaded for `&self`.
            unsafe {
                match format {
                    IspcFormat::Bc1 => (self.bc1)(&surface, out.as_mut_ptr()),
                    IspcFormat::Bc3 => (self.bc3)(&surface, out.as_mut_ptr()),
                    IspcFormat::Bc6h => (self.bc6h)(&surface, out.as_mut_ptr(), settings.0.as_ptr().cast()),
                    IspcFormat::Bc7Fast | IspcFormat::Bc7AlphaFast => {
                        (self.bc7)(&surface, out.as_mut_ptr(), settings.0.as_ptr().cast())
                    }
                }
            }
        };
        if parallel_safe(format) {
            rows.par_bridge().for_each(one_row);
        } else {
            // The DLL's BC6H and BC7 encoders aren't re-entrant (concurrent calls change a share of the blocks and make the
            // output differ run to run; APE and the C# call it from a parallel_for and inherit that), so its rows go
            // one at a time under the lock: deterministic output, the same blocks a serial call makes.
            let _guard = self.encoder_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            rows.for_each(one_row);
        }
        Ok(())
    }
}

impl IspcCompressor for Ispc {
    fn compress(
        &self,
        format: IspcFormat,
        src: &[u8],
        width: usize,
        height: usize,
        bytes_per_pixel: usize,
        dst: &mut [u8],
    ) -> DataResult<()> {
        Ok(self.compress_image(format, src, width, height, bytes_per_pixel, dst)?)
    }
}
