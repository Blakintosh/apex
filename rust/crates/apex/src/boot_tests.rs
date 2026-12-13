//! Tests of how Apex starts (AP-BOOT-05, AP-BOOT-14).

#![allow(clippy::disallowed_methods, reason = "the tests run a copy of the test exe in a scratch folder and read what it left")]

use std::path::PathBuf;

/// The child half of the DLL test: does nothing unless the parent set `APEX_DLL_CHILD` (`harden` or `control`). It
/// loads `dxgi.dll` by its bare name and writes the path of the module that answered (or the error) to the file.
#[test]
#[allow(unsafe_code, reason = "loads a DLL by name through kernel32, which is what the test is about")]
fn ap_boot_05_child() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> isize;
        fn GetModuleFileNameW(module: isize, buffer: *mut u16, size: u32) -> u32;
    }
    let (Some(mode), Some(out)) = (std::env::var("APEX_DLL_CHILD").ok(), std::env::var_os("APEX_DLL_OUT")) else { return };
    if mode == "harden" {
        winx::dll_dirs::harden_dll_search().unwrap();
    }
    let name: Vec<u16> = "dxgi.dll\0".encode_utf16().collect();
    // SAFETY: `name` is a null-terminated UTF-16 string.
    let module = unsafe { LoadLibraryW(name.as_ptr()) };
    let text = if module == 0 {
        "failed".to_owned()
    } else {
        let mut buffer = [0u16; 520];
        // SAFETY: the buffer's length is passed; `module` is the handle just loaded.
        let n = unsafe { GetModuleFileNameW(module, buffer.as_mut_ptr(), 520) };
        String::from_utf16_lossy(&buffer[..n as usize])
    };
    std::fs::write(out, text).unwrap();
}

/// Runs a copy of the test exe from `dir`, which holds a stray `dxgi.dll`, in `mode`; returns what it loaded.
fn load_dxgi_beside_the_exe(mode: &str) -> String {
    let dir = std::env::temp_dir().join(format!("apex-dll-{mode}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let exe: PathBuf = dir.join("apex_dll_probe.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    // A DXVK stand-in: not a real DLL, so if it is loaded the load fails or the path is this folder's.
    std::fs::write(dir.join("dxgi.dll"), b"MZ not a library").unwrap();
    let out = dir.join("loaded.txt");
    let run = std::process::Command::new(&exe)
        .args(["ap_boot_05_child", "--nocapture", "--test-threads=1"])
        .env("APEX_DLL_CHILD", mode)
        .env("APEX_DLL_OUT", &out)
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let loaded = std::fs::read_to_string(&out).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    loaded
}

#[test]
fn ap_boot_05_a_stray_dxgi_dll_beside_the_exe_never_loads() {
    if std::env::var_os("APEX_DLL_CHILD").is_some() {
        return;
    }
    // The control: without the hardening the stray file is the first place Windows looks, so the probe is real.
    let control = load_dxgi_beside_the_exe("control");
    assert!(control == "failed" || control.to_ascii_lowercase().contains("apex-dll-control"), "the stray DLL was not found first: {control}");
    // With it, `dxgi.dll` is the system's.
    let hardened = load_dxgi_beside_the_exe("harden").to_ascii_lowercase();
    assert!(hardened.contains(r"\windows\system32\dxgi.dll"), "loaded {hardened}");
}

/// The order `main` follows (AP-BOOT-14): ui.json, then the saved theme, then Titanium's init (which registers the
/// bundled fonts), then the window, so the window opens in the saved theme with no flash of the Windows one.
#[test]
#[allow(clippy::panic, reason = "a failed lookup names the missing line")]
fn ap_boot_14_the_saved_theme_is_applied_before_the_window_exists() {
    let main = include_str!("main.rs");
    let at = |needle: &str| main.find(needle).unwrap_or_else(|| panic!("main.rs no longer has {needle}"));
    let order = [
        at("chrome::crash::install("),
        at("persist::settings::load(cx)"),
        at("chrome::theme::choose(&saved.theme"),
        at("titanium::init(theme, cx)"),
        at("hole_window_options_sized("),
        at("open_hole_window(options"),
    ];
    assert!(order.windows(2).all(|w| w[0] < w[1]), "startup order changed: {order:?}");
}
