//! `.exr` sources through the install's OpenEXR 2.1 (`<BO3>\bin\openexr64r.dll`, `Imf_2_1::RgbaInputFile`), loaded and
//! called exactly as C# `NativeLibs.GetExr` / `SourceImageLoader.ReadExrHalves` do (APE, 0x140405EB0): a 1024-byte
//! zeroed object, the data window as RGBA halves, all reads under one global lock (Imf_2_1 crashes when several threads
//! read at once). The DLL is never copied. A C++ exception from a bad file ends the reading
//! thread (see [`reader_filter`]) and is reported as an error.
#![allow(
    unsafe_code,
    reason = "the FFI boundary to the install's OpenEXR DLL; every unsafe block carries a SAFETY comment"
)]

use std::collections::HashMap;
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, Once};

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Globalization::{CP_ACP, WideCharToMultiByte};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter};
use windows::Win32::System::Threading::{
    CreateThread, ExitThread, INFINITE, GetCurrentThreadId, GetThreadId, ResumeThread, THREAD_CREATE_SUSPENDED, WaitForSingleObject,
};
use windows::core::{HSTRING, PCSTR, s};

use crate::io::{DataError, DataResult};

type Ctor = unsafe extern "C-unwind" fn(*mut c_void, *const u8, i32) -> *mut c_void;
type Dtor = unsafe extern "C-unwind" fn(*mut c_void);
type DataWindow = unsafe extern "C-unwind" fn(*mut c_void) -> *const i32;
type SetFrameBuffer = unsafe extern "C-unwind" fn(*mut c_void, *mut c_void, usize, usize);
type ReadPixels = unsafe extern "C-unwind" fn(*mut c_void, i32, i32);

#[derive(Clone, Copy)]
struct Exr {
    ctor: Ctor,
    dtor: Dtor,
    data_window: DataWindow,
    set_frame_buffer: SetFrameBuffer,
    read_pixels: ReadPixels,
}

static ROOT: Mutex<Option<PathBuf>> = Mutex::new(None);
static LIBS: Mutex<Option<HashMap<PathBuf, Exr>>> = Mutex::new(None);
/// Imf_2_1 crashes when several threads read files at once (a cube's faces converted in parallel).
static EXR_LOCK: Mutex<()> = Mutex::new(());

/// Names the install whose `bin\openexr64r.dll` reads `.exr` sources (the last one set wins).
pub fn set_install_root(root: &Path) {
    if let Ok(mut r) = ROOT.lock() {
        *r = Some(root.to_path_buf());
    }
}

fn load_lib(root: &Path) -> DataResult<Exr> {
    let path = root.join("bin").join("openexr64r.dll");
    let mut libs = LIBS.lock().map_err(|_| DataError::Invalid("OpenEXR state poisoned".into()))?;
    let map = libs.get_or_insert_with(HashMap::new);
    if let Some(e) = map.get(&path) {
        return Ok(*e);
    }
    if !path.is_file() {
        return Err(DataError::Unsupported(format!("openexr64r.dll not found in the BO3 install (bin): {}", path.display())));
    }
    // openexr64r.dll imports zlib64r.dll from the same folder.
    // SAFETY: loads a DLL by full path; its exports are looked up by their mangled names and called with the
    // signatures Imf_2_1 documents (the C# makes the same calls).
    let exr = unsafe {
        let module = LoadLibraryExW(&HSTRING::from(path.as_os_str()), None, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)
            .map_err(|e| DataError::Unsupported(format!("loading {}: {e}", path.display())))?;
        let get = |name: PCSTR| {
            GetProcAddress(module, name).ok_or_else(|| DataError::Unsupported(format!("openexr64r.dll has no export {}", name.display())))
        };
        type Raw = unsafe extern "system" fn() -> isize;
        Exr {
            ctor: std::mem::transmute::<Raw, Ctor>(get(s!("??0RgbaInputFile@Imf_2_1@@QEAA@QEBDH@Z"))?),
            dtor: std::mem::transmute::<Raw, Dtor>(get(s!("??1RgbaInputFile@Imf_2_1@@UEAA@XZ"))?),
            data_window: std::mem::transmute::<Raw, DataWindow>(get(s!(
                "?dataWindow@RgbaInputFile@Imf_2_1@@QEBAAEBV?$Box@V?$Vec2@H@Imath_2_1@@@Imath_2_1@@XZ"
            ))?),
            set_frame_buffer: std::mem::transmute::<Raw, SetFrameBuffer>(get(s!("?setFrameBuffer@RgbaInputFile@Imf_2_1@@QEAAXPEAURgba@2@_K1@Z"))?),
            read_pixels: std::mem::transmute::<Raw, ReadPixels>(get(s!("?readPixels@RgbaInputFile@Imf_2_1@@QEAAXHH@Z"))?),
        }
    };
    map.insert(path, exr);
    Ok(exr)
}

/// The path in the ANSI code page, NUL-terminated (`Encoding.Default.GetBytes(path + "\0")`).
fn ansi(path: &Path) -> Vec<u8> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    // SAFETY: both calls read `wide` and write only into `out`, which the first call sized.
    unsafe {
        let n = WideCharToMultiByte(CP_ACP, 0, &wide, None, PCSTR::null(), None);
        let mut out = vec![0u8; n.max(0) as usize + 1];
        if n > 0 {
            WideCharToMultiByte(CP_ACP, 0, &wide, Some(&mut out[..n as usize]), PCSTR::null(), None);
        }
        out
    }
}

/// One read, run on a thread of its own so a C++ exception from the DLL (a damaged file) can end that thread alone.
struct Job {
    exr: Exr,
    name: Vec<u8>,
    obj: *mut c_void,
    /// `Some` once the read ran to its end: the window and its halves, or why it was refused.
    result: Option<DataResult<(usize, usize, Vec<u16>)>>,
    path: PathBuf,
}

/// The thread currently reading, whose uncaught exception the filter turns into that thread's end.
static READER_THREAD: AtomicU32 = AtomicU32::new(0);
static PREVIOUS_FILTER: AtomicUsize = AtomicUsize::new(0);
static FILTER_SET: Once = Once::new();

/// Imf throws C++ exceptions on bad files. They cannot be caught from Rust, and they unwind to the thread's start
/// with no handler, so this filter ends the reading thread there (leaking whatever it held) and lets any other thread's
/// exception go on to the filter that was set before.
unsafe extern "system" fn reader_filter(info: *const EXCEPTION_POINTERS) -> i32 {
    // SAFETY: plain thread queries and exit; `info` is only handed on.
    unsafe {
        if READER_THREAD.load(Ordering::SeqCst) == GetCurrentThreadId() {
            ExitThread(0xE000_0001);
        }
        let previous = PREVIOUS_FILTER.load(Ordering::SeqCst);
        if previous != 0 {
            let f = std::mem::transmute::<usize, unsafe extern "system" fn(*const EXCEPTION_POINTERS) -> i32>(previous);
            return f(info);
        }
    }
    0 // EXCEPTION_CONTINUE_SEARCH
}

/// The thread's body: the C#'s calls in order. Declared `C-unwind` so nothing in Rust sits between the DLL's exception
/// and the filter.
unsafe extern "C-unwind" fn read_job(param: *mut c_void) -> u32 {
    // SAFETY: `param` is the `Job` the spawning thread keeps alive until this thread has ended; see `read_halves`.
    unsafe {
        let job = &mut *param.cast::<Job>();
        let exr = job.exr;
        let obj = job.obj;
        (exr.ctor)(obj, job.name.as_ptr(), 0);
        let dw = std::slice::from_raw_parts((exr.data_window)(obj), 4);
        let (min_x, min_y, max_x, max_y) = (dw[0], dw[1], dw[2], dw[3]);
        let (w, h) = (i64::from(max_x) - i64::from(min_x) + 1, i64::from(max_y) - i64::from(min_y) + 1);
        if w <= 0 || h <= 0 || w * h > (1 << 30) {
            job.result = Some(Err(DataError::Invalid(format!("Invalid EXR data window in '{}'.", job.path.display()))));
            (exr.dtor)(obj);
            return 0;
        }
        let mut halves = vec![0u16; (w * h * 4) as usize];
        let base = halves.as_mut_ptr().cast::<u8>().wrapping_offset(-(8 * i64::from(min_x) + 8 * w * i64::from(min_y)) as isize);
        (exr.set_frame_buffer)(obj, base.cast(), 1, w as usize);
        (exr.read_pixels)(obj, min_y, max_y);
        (exr.dtor)(obj);
        job.result = Some(Ok((w as usize, h as usize, halves)));
    }
    0
}

/// The data window as RGBA halves.
pub fn read_halves(path: &Path) -> DataResult<(usize, usize, Vec<u16>)> {
    let root = ROOT.lock().ok().and_then(|r| r.clone());
    let Some(root) = root else {
        return Err(DataError::Unsupported("openexr64r.dll: no BO3 install is open".into()));
    };
    let exr = load_lib(&root)?;
    let failed = || DataError::Invalid(format!("OpenEXR failed to read '{}'.", path.display()));
    let _guard = EXR_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // sizeof(RgbaInputFile) is 56 in APE's build; the C# gives it 1024 zeroed bytes.
    let mut object = vec![0u128; 64];
    let mut job = Job { exr, name: ansi(path), obj: object.as_mut_ptr().cast(), result: None, path: path.to_path_buf() };
    // SAFETY: the job and the object outlive the thread (it is waited for below); the filter is process-wide but only
    // acts on the reader thread.
    unsafe {
        FILTER_SET.call_once(|| {
            let previous = SetUnhandledExceptionFilter(Some(reader_filter));
            PREVIOUS_FILTER.store(previous.map_or(0, |f| f as usize), Ordering::SeqCst);
        });
        let start = std::mem::transmute::<unsafe extern "C-unwind" fn(*mut c_void) -> u32, unsafe extern "system" fn(*mut c_void) -> u32>(read_job);
        // Suspended, so the thread's id is published before it can throw.
        let handle = CreateThread(None, 0, Some(start), Some((&raw mut job).cast()), THREAD_CREATE_SUSPENDED, None).map_err(|_| failed())?;
        READER_THREAD.store(GetThreadId(handle), Ordering::SeqCst);
        ResumeThread(handle);
        WaitForSingleObject(handle, INFINITE);
        READER_THREAD.store(0, Ordering::SeqCst);
        let _ = CloseHandle(handle);
    }
    job.result.take().unwrap_or_else(|| Err(failed()))
}
