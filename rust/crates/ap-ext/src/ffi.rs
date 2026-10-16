//! Every `unsafe` line in ap-ext: loading a preview module and calling the six C exports of
//! `docs/plugin-abi/apex_sim.h` (ABI 1), the floating-point control register, a held file's real path, the Windows
//! system folder, and DPAPI for the consent store. Everything above this module is safe Rust and treats a module as
//! data plus a handful of calls whose results it checks.
//!
//! # The safety contract with a module
//!
//! A preview module runs inside Apex's process. Nothing here can stop a hostile or broken module from corrupting
//! memory or crashing Apex: the user agreed to load that exact file, by its SHA-256, and that consent is the gate. What
//! this module guarantees is that *Apex* keeps its side of the header's contract, so a module that keeps its side is
//! never handed something invalid:
//!
//! - **What a module may do.** Read and write only within the `size` Apex sets at the start of every struct it passes;
//!   read the key/value strings passed to `apex_sim_create`; return a pointer from `apex_sim_create` that Apex passes
//!   back, unchanged, to `apex_sim_reset`, `apex_sim_step` and exactly one `apex_sim_destroy`. It may not keep any
//!   pointer Apex gave it past the call, start threads that outlive a call, load other DLLs, let an exception escape,
//!   or leave the floating-point control state changed.
//! - **Buffers.** Every struct Apex passes out (`ApexSimInfo`, `ApexSimInput`, `ApexSimOutput`, the create error
//!   buffer) is zero-filled, has its `size` set to the ABI 1 layout, and is followed by [`CANARY_BYTES`] guard bytes
//!   ([`Guarded`]). After the call Apex checks them: a write past the size turns the module off before anything reads
//!   the damage. The key/value block for create lives only for that call and is freed when it returns. Strings coming
//!   back (`id`, `version`, `note`, the error) are read only up to their fixed capacity, never past it, and a missing
//!   NUL ends the text at the capacity.
//! - **Lifetimes.** A [`Library`] stays loaded while any [`Exports`] taken from it can be called: the host holds the
//!   library until it is dropped, and destroys every live simulation before that. A simulation pointer is used only
//!   between its create and its destroy; after destroy it is never passed again.
//! - **Threading.** Every type that can reach a module (`Library`, the simulation handles) is `!Send` and `!Sync`, so
//!   the compiler keeps all calls on the thread that loaded the module, as the header promises modules one thread.
//! - **Floating point.** [`fp_state`] reads MXCSR before a call and [`fp_restore`] puts its control bits back after,
//!   reporting whether the module changed them (Apex's renderer must stay bit-exact with APE's).

#![allow(unsafe_code, reason = "the module boundary: see the module docs for the contract")]

use std::ffi::c_void;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

/// Guard bytes after every buffer Apex hands a module.
pub const CANARY_BYTES: usize = 32;
pub const CANARY_BYTE: u8 = 0xA5;

pub const ID_CAPACITY: usize = 64;
pub const VERSION_CAPACITY: usize = 32;
pub const NOTE_CAPACITY: usize = 160;
pub const ERROR_CAPACITY: usize = 256;

/// `ApexSimKv`.
#[repr(C)]
pub struct Kv {
    pub key: *const u8,
    pub value: *const u8,
}

/// `ApexSimInfo`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Info {
    pub size: u32,
    pub abi: u32,
    pub id: [u8; ID_CAPACITY],
    pub version: [u8; VERSION_CAPACITY],
}

/// `ApexSimInput`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Input {
    pub size: u32,
    pub dt: f32,
    pub ads: f32,
    pub shots: u32,
    pub reserved: u32,
}

/// `ApexSimOutput`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Output {
    pub size: u32,
    pub supported: u32,
    pub view_angles: [f32; 3],
    pub view_origin: [f32; 3],
    pub gun_angles: [f32; 3],
    pub gun_origin: [f32; 3],
    pub note: [u8; NOTE_CAPACITY],
}

/// A value followed by guard bytes, zero-filled. `repr(C)` with a byte array after it: the canary starts exactly at
/// `size_of::<T>()`, where a module's write past the size it was given lands.
#[repr(C)]
pub struct Guarded<T: Copy> {
    pub value: T,
    canary: [u8; CANARY_BYTES],
}

impl<T: Copy> Guarded<T> {
    /// A zeroed `T` (every ABI struct is plain data, so all-zero is a valid value) and an intact canary.
    pub fn zeroed() -> Box<Self> {
        // SAFETY: `T` is one of this module's repr(C) ABI structs or a byte array: integers, floats and byte arrays,
        // for which all-zero bytes are a valid value.
        let value = unsafe { std::mem::zeroed::<T>() };
        Box::new(Guarded { value, canary: [CANARY_BYTE; CANARY_BYTES] })
    }

    /// Zero the value again (the canary is left as it is: a broken one stays broken).
    pub fn clear(&mut self) {
        // SAFETY: as in `zeroed`.
        self.value = unsafe { std::mem::zeroed::<T>() };
    }

    pub fn canary_intact(&self) -> bool {
        self.canary.iter().all(|&b| b == CANARY_BYTE)
    }

    pub fn as_mut_ptr(&mut self) -> *mut T {
        &mut self.value
    }
}

/// Text a module wrote into a fixed field, up to the first NUL (or the field's end), exactly as written: for comparing
/// (an id), never for showing.
pub fn raw_text(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

/// Text for showing: control characters as spaces, trimmed, so a note can't break the line it's shown on.
pub fn shown_text(field: &[u8]) -> String {
    let raw: String = raw_text(field).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    crate::text::trim(&raw).to_owned()
}

// ── The floating-point control state ─────────────────────────────────────────

/// MXCSR's control bits: exception masks, rounding, flush-to-zero and denormals-are-zero (not the status flags).
const MXCSR_CONTROL: u32 = 0xFFC0;

/// MXCSR's control bits now.
pub fn fp_state() -> u32 {
    read_mxcsr() & MXCSR_CONTROL
}

/// True when a call changed the floating-point control state since `before`, which is then put back.
pub fn fp_restore(before: u32) -> bool {
    let now = read_mxcsr();
    if now & MXCSR_CONTROL == before {
        return false;
    }
    write_mxcsr((now & !MXCSR_CONTROL) | before);
    true
}

#[cfg(target_arch = "x86_64")]
fn read_mxcsr() -> u32 {
    let mut v: u32 = 0;
    // SAFETY: stmxcsr stores the 32-bit MXCSR into the local `v`, a valid, aligned, writable u32. x86-64 always has SSE.
    unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &mut v, options(nostack, preserves_flags)) };
    v
}

#[cfg(target_arch = "x86_64")]
fn write_mxcsr(v: u32) {
    // SAFETY: ldmxcsr loads MXCSR from the local `v`; the value is the register as read with only its control bits
    // set back to an earlier valid state, so no reserved bit is set (which would fault).
    unsafe { std::arch::asm!("ldmxcsr [{}]", in(reg) &v, options(nostack, preserves_flags)) };
}

#[cfg(not(target_arch = "x86_64"))]
fn read_mxcsr() -> u32 {
    0
}

#[cfg(not(target_arch = "x86_64"))]
fn write_mxcsr(_: u32) {}

// ── Loading ───────────────────────────────────────────────────────────────────

/// The six exports, as plain function pointers (x64 Windows has one calling convention).
#[derive(Clone, Copy)]
pub struct Exports {
    abi_version: unsafe extern "C" fn() -> u32,
    info: unsafe extern "C" fn(*mut Info) -> i32,
    create: unsafe extern "C" fn(*const Kv, u32, *mut u8, u32) -> *mut c_void,
    reset: unsafe extern "C" fn(*mut c_void),
    step: unsafe extern "C" fn(*mut c_void, *const Input, *mut Output) -> i32,
    destroy: unsafe extern "C" fn(*mut c_void),
}

pub const EXPORT_NAMES: [&str; 6] =
    ["apex_sim_abi_version", "apex_sim_info", "apex_sim_create", "apex_sim_reset", "apex_sim_step", "apex_sim_destroy"];

/// A loaded module. Freed when dropped; `!Send`, so it is used and freed on the thread that loaded it.
pub struct Library {
    #[cfg(windows)]
    module: windows::Win32::Foundation::HMODULE,
    _not_send: PhantomData<*const ()>,
}

impl Drop for Library {
    fn drop(&mut self) {
        #[cfg(windows)]
        // SAFETY: `module` came from a successful LoadLibraryExW and is freed exactly once, here. The host destroys
        // every simulation and drops every Exports copy's user before dropping the library (see the module docs).
        unsafe {
            let _ = windows::Win32::Foundation::FreeLibrary(self.module);
        }
    }
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

impl Library {
    /// Loads `path` by that path alone, its imports from System32 only (never the module's folder, PATH or the current
    /// directory). On failure, the Win32 error.
    #[cfg(windows)]
    pub fn load(path: &Path) -> Result<Library, u32> {
        use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
        use windows::core::PCWSTR;
        let w = wide(path);
        // SAFETY: `w` is a NUL-terminated UTF-16 path that outlives the call. Loading runs the module's DllMain: that
        // is the code the user consented to run, by hash, and the caller flushed the session journal first.
        match unsafe { LoadLibraryExW(PCWSTR(w.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) } {
            Ok(module) => Ok(Library { module, _not_send: PhantomData }),
            Err(e) => Err((e.code().0 as u32) & 0xFFFF),
        }
    }

    #[cfg(windows)]
    fn export(&self, name: &str) -> Option<unsafe extern "system" fn() -> isize> {
        let mut c = name.as_bytes().to_vec();
        c.push(0);
        // SAFETY: `module` is loaded (self is alive) and `c` is a NUL-terminated ASCII name that outlives the call.
        unsafe { windows::Win32::System::LibraryLoader::GetProcAddress(self.module, windows::core::PCSTR(c.as_ptr())) }
    }

    /// The six exports, or the name of the first one missing.
    #[cfg(windows)]
    pub fn exports(&self) -> Result<Exports, &'static str> {
        let mut found = [None; 6];
        for (slot, name) in found.iter_mut().zip(EXPORT_NAMES) {
            *slot = Some(self.export(name).ok_or(name)?);
        }
        let [Some(a), Some(i), Some(c), Some(r), Some(s), Some(d)] = found else { return Err(EXPORT_NAMES[0]) };
        // SAFETY: each address is the named export of the module; apex_sim.h declares each with exactly the signature
        // it is cast to here (C linkage, the x64 calling convention). A module whose exports differ breaks the ABI it
        // reported, which the user consented to load; the pointers are only called while `self` stays loaded.
        unsafe {
            Ok(Exports {
                abi_version: std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn() -> u32>(
                    a,
                ),
                info: std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn(*mut Info) -> i32>(
                    i,
                ),
                create: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "C" fn(*const Kv, u32, *mut u8, u32) -> *mut c_void,
                >(c),
                reset: std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn(*mut c_void)>(
                    r,
                ),
                step: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "C" fn(*mut c_void, *const Input, *mut Output) -> i32,
                >(s),
                destroy: std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn(*mut c_void)>(
                    d,
                ),
            })
        }
    }

    #[cfg(not(windows))]
    pub fn load(_: &Path) -> Result<Library, u32> {
        Err(193)
    }

    #[cfg(not(windows))]
    pub fn exports(&self) -> Result<Exports, &'static str> {
        Err(EXPORT_NAMES[0])
    }
}

/// A simulation pointer a module returned from create; passed back only to that module, until destroyed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SimPtr(*mut c_void);

impl Exports {
    /// `apex_sim_abi_version()`.
    pub fn abi_version(&self, _lib: &Library) -> u32 {
        // SAFETY: the export takes nothing; `_lib` proves the module is still loaded.
        unsafe { (self.abi_version)() }
    }

    /// `apex_sim_info(info)`: `info` is zeroed with its size set by the caller.
    pub fn info(&self, _lib: &Library, info: &mut Guarded<Info>) -> i32 {
        // SAFETY: `info` points at a live, zeroed ApexSimInfo whose size field says its own size, followed by guard
        // bytes the caller checks afterwards.
        unsafe { (self.info)(info.as_mut_ptr()) }
    }

    /// `apex_sim_create(kv, count, err, errCap)` over `values`; the key/value block lives only for the call.
    pub fn create(
        &self,
        _lib: &Library,
        values: &[(String, String)],
        err: &mut Guarded<[u8; ERROR_CAPACITY]>,
    ) -> Option<SimPtr> {
        let mut text: Vec<Vec<u8>> = Vec::with_capacity(values.len() * 2);
        for (k, v) in values {
            text.push(k.bytes().chain(std::iter::once(0)).collect());
            text.push(v.bytes().chain(std::iter::once(0)).collect());
        }
        let kv: Vec<Kv> = text.chunks(2).map(|p| Kv { key: p[0].as_ptr(), value: p[1].as_ptr() }).collect();
        let count = u32::try_from(kv.len()).unwrap_or(u32::MAX);
        let kv_ptr = if kv.is_empty() { std::ptr::null() } else { kv.as_ptr() };
        // SAFETY: `kv` holds `count` pairs of pointers to NUL-terminated strings in `text`, both alive until this call
        // returns (and freed after: the module may not keep them); null only when count is 0, as the header allows.
        // `err` is ERROR_CAPACITY writable bytes followed by guard bytes the caller checks.
        let sim = unsafe { (self.create)(kv_ptr, count, err.as_mut_ptr().cast::<u8>(), ERROR_CAPACITY as u32) };
        drop(kv);
        drop(text);
        (!sim.is_null()).then_some(SimPtr(sim))
    }

    /// `apex_sim_reset(sim)`.
    pub fn reset(&self, _lib: &Library, sim: SimPtr) {
        // SAFETY: `sim` came from this module's create and hasn't been destroyed (the caller nulls its slot on destroy).
        unsafe { (self.reset)(sim.0) }
    }

    /// `apex_sim_step(sim, input, output)`: `input` filled and `output` zeroed with their sizes set by the caller.
    pub fn step(&self, _lib: &Library, sim: SimPtr, input: &mut Guarded<Input>, output: &mut Guarded<Output>) -> i32 {
        // SAFETY: `sim` is live (as for reset); `input` and `output` are live ABI 1 structs with their size fields set,
        // each followed by guard bytes the caller checks.
        unsafe { (self.step)(sim.0, input.as_mut_ptr(), output.as_mut_ptr()) }
    }

    /// `apex_sim_destroy(sim)`: the pointer is never used again.
    pub fn destroy(&self, _lib: &Library, sim: SimPtr) {
        // SAFETY: `sim` is live and this is its one destroy: the caller forgets it afterwards.
        unsafe { (self.destroy)(sim.0) }
    }
}

// ── Files ─────────────────────────────────────────────────────────────────────

/// Where an open file or folder really is, every junction and link resolved (no `\\?\` prefix); `None` when Windows
/// can't say.
#[cfg(windows)]
pub fn final_path(handle: &impl std::os::windows::io::AsRawHandle) -> Option<PathBuf> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW};
    let h = HANDLE(handle.as_raw_handle());
    let mut buf = vec![0u16; 520];
    loop {
        // SAFETY: `h` is an open handle borrowed for the call; `buf` is writable for its whole length.
        let n = unsafe { GetFinalPathNameByHandleW(h, &mut buf, FILE_NAME_NORMALIZED) } as usize;
        if n == 0 {
            return None;
        }
        if n < buf.len() {
            let s = String::from_utf16_lossy(&buf[..n]);
            let plain = if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
                format!(r"\\{rest}")
            } else if let Some(rest) = s.strip_prefix(r"\\?\") {
                rest.to_owned()
            } else {
                s
            };
            return Some(PathBuf::from(plain));
        }
        if buf.len() > 32 * 1024 {
            return None;
        }
        buf = vec![0u16; n + 1];
    }
}

/// The Windows system folder (System32), from Windows itself rather than the environment.
#[cfg(windows)]
pub fn system_directory() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut buf = vec![0u16; 260];
    // SAFETY: `buf` is writable for its whole length, which is what the call is told.
    let n = unsafe { windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut buf)) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])))
}

#[cfg(not(windows))]
pub fn system_directory() -> Option<PathBuf> {
    None
}

/// Whether the module at `path` is loaded in this process (diagnostics and tests).
#[cfg(windows)]
pub fn is_loaded(path: &Path) -> bool {
    let w = wide(path);
    // SAFETY: `w` is a NUL-terminated path alive for the call; GetModuleHandleW takes no reference to the module.
    unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(windows::core::PCWSTR(w.as_ptr())) }.is_ok()
}

// ── DPAPI ─────────────────────────────────────────────────────────────────────

/// `CryptProtectData` / `CryptUnprotectData` for the current Windows user with `entropy`, no UI; `None` on failure.
#[cfg(windows)]
pub fn dpapi(input: &[u8], entropy: &[u8], protect: bool) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    let data = CRYPT_INTEGER_BLOB { cbData: u32::try_from(input.len()).ok()?, pbData: input.as_ptr().cast_mut() };
    let extra = CRYPT_INTEGER_BLOB { cbData: u32::try_from(entropy.len()).ok()?, pbData: entropy.as_ptr().cast_mut() };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: both input blobs point at slices alive for the call, which only reads them; `out` is a valid out-param
    // that receives a LocalAlloc'd buffer on success.
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &data,
                windows::core::PCWSTR::null(),
                Some(&extra),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(&data, None, Some(&extra), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        }
    };
    ok.ok()?;
    if out.pbData.is_null() {
        return None;
    }
    // SAFETY: on success `out` describes cbData readable bytes that we copy, then free once with LocalFree.
    let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
    // SAFETY: the buffer came from the call above and is freed exactly once.
    unsafe {
        LocalFree(Some(HLOCAL(out.pbData.cast())));
    }
    Some(bytes)
}

#[cfg(not(windows))]
pub fn dpapi(_: &[u8], _: &[u8], _: bool) -> Option<Vec<u8>> {
    None
}

#[cfg(test)]
pub(crate) mod fixture {
    //! The test fixture's own counters (not ABI): live simulations and steps that reached it.
    use super::*;

    /// Calls the loaded module's `extern "C" fn() -> i32` export `name` (the fixture's `fixture_live`, `fixture_steps`).
    pub fn counter(path: &Path, name: &str) -> Option<i32> {
        use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        let w = wide(path);
        let mut c = name.as_bytes().to_vec();
        c.push(0);
        // SAFETY: test-only; the path and name are NUL-terminated and alive for the calls.
        let module = unsafe { GetModuleHandleW(windows::core::PCWSTR(w.as_ptr())) }.ok()?;
        // SAFETY: as above; the module stays loaded by the host under test for the duration of the call.
        let f = unsafe { GetProcAddress(module, windows::core::PCSTR(c.as_ptr())) }?;
        // SAFETY: the fixture declares both counters as `int32_t f(void)` (Apex.Shots/Fixtures/simulator/sim_fixture.c).
        Some(unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn() -> i32>(f)() })
    }
}
