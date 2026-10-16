//! The ISPC texture compressor APE uses, loaded from the install's `bin\ispc_texcomp64r.dll` (C# `NativeLibs`,
//! `BlockCompression`), behind the data layer's [`IspcCompressor`]. Its output depends on that build, so Apex calls
//! the same DLL rather than re-implementing it.

use std::ffi::c_void;
use std::path::Path;

use ap_render_data::conversion::images::{IspcCompressor, IspcFormat};
use ap_render_data::io::{DataError, DataResult};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
use windows::core::{HSTRING, PCSTR, s};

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

/// Room for `bc7_enc_settings` / `bc6h_enc_settings` (each well under this).
#[repr(C, align(8))]
struct Settings([u8; 256]);

pub struct IspcDll {
    _module: HMODULE,
    bc1: Compress,
    bc3: Compress,
    bc6h: CompressWith,
    bc7: CompressWith,
    bc6h_fast: Settings,
    bc7_fast: Settings,
    bc7_alpha_fast: Settings,
}

// SAFETY: the DLL's entry points are pure functions of their arguments, and the profile settings are read-only after
// load; APE itself calls them from a parallel_for.
unsafe impl Send for IspcDll {}
// SAFETY: as above.
unsafe impl Sync for IspcDll {}

fn proc<T>(module: HMODULE, name: PCSTR) -> Option<T> {
    // SAFETY: `name` is a NUL-terminated literal; the module is loaded.
    let f = unsafe { GetProcAddress(module, name) }?;
    // SAFETY: `T` is the documented C signature of that export (a function pointer of the same size).
    Some(unsafe { std::mem::transmute_copy::<unsafe extern "system" fn() -> isize, T>(&f) })
}

impl IspcDll {
    /// Loads `<install>\bin\ispc_texcomp64r.dll`; `None` when it isn't there or lacks an entry point.
    pub fn load(install_root: &Path) -> Option<IspcDll> {
        let path = install_root.join("bin").join("ispc_texcomp64r.dll");
        if !path.is_file() {
            return None;
        }
        // SAFETY: loading the install's own DLL by full path, as APE does.
        let module = unsafe { LoadLibraryExW(&HSTRING::from(path.as_os_str()), None, LOAD_WITH_ALTERED_SEARCH_PATH) }.ok()?;
        let profile = |name: PCSTR| -> Option<Settings> {
            let f: Profile = proc(module, name)?;
            let mut s = Settings([0; 256]);
            // SAFETY: the profile function fills a settings struct, which `s` has room for.
            unsafe { f(s.0.as_mut_ptr().cast()) };
            Some(s)
        };
        Some(IspcDll {
            bc1: proc(module, s!("CompressBlocksBC1"))?,
            bc3: proc(module, s!("CompressBlocksBC3"))?,
            bc6h: proc(module, s!("CompressBlocksBC6H"))?,
            bc7: proc(module, s!("CompressBlocksBC7"))?,
            bc6h_fast: profile(s!("GetProfile_bc6h_fast"))?,
            bc7_fast: profile(s!("GetProfile_fast"))?,
            bc7_alpha_fast: profile(s!("GetProfile_alpha_fast"))?,
            _module: module,
        })
    }
}

impl IspcCompressor for IspcDll {
    fn compress(&self, format: IspcFormat, src: &[u8], width: usize, height: usize, bytes_per_pixel: usize, dst: &mut [u8]) -> DataResult<()> {
        let block = if format == IspcFormat::Bc1 { 8 } else { 16 };
        let (bw, bh) = (width / 4, height / 4);
        let stride = width * bytes_per_pixel;
        if src.len() < stride * height || dst.len() < bw * bh * block {
            return Err(DataError::Invalid(format!("ISPC: buffers too small for {width}×{height}")));
        }
        // APE compresses one row of 4×4 blocks per call (its parallel_for body 0x14040A3F0).
        for row in 0..bh {
            let surface = Surface { ptr: src[row * 4 * stride..].as_ptr(), width: width as i32, height: 4, stride: stride as i32 };
            let out = dst[row * bw * block..].as_mut_ptr();
            // SAFETY: the surface covers 4 rows of `stride` bytes inside `src`; `out` has room for `bw` blocks; the
            // settings are what the DLL's own profile functions filled.
            unsafe {
                match format {
                    IspcFormat::Bc1 => (self.bc1)(&surface, out),
                    IspcFormat::Bc3 => (self.bc3)(&surface, out),
                    IspcFormat::Bc6h => (self.bc6h)(&surface, out, self.bc6h_fast.0.as_ptr().cast()),
                    IspcFormat::Bc7Fast => (self.bc7)(&surface, out, self.bc7_fast.0.as_ptr().cast()),
                    IspcFormat::Bc7AlphaFast => (self.bc7)(&surface, out, self.bc7_alpha_fast.0.as_ptr().cast()),
                }
            }
        }
        Ok(())
    }
}
