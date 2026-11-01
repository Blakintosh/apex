//! Embeds the C# app's `apex.ico` as icon resource 1: Explorer shows it for the exe, and GPUI loads that resource for
//! the window class, so the taskbar, Alt+Tab and the window menu show it too.

use std::path::PathBuf;

// allow: a build script, not the app; the app tier's IO rule doesn't apply here.
#[allow(clippy::disallowed_methods)]
fn main() {
    // Installs keep DXVK's dxgi.dll and d3d11.dll (and others) beside the exe in the BO3 bin folder for the Mod Tools. Static imports
    // resolve from the exe's folder before main runs, so these are delay-loaded instead: they load on first use, after main's
    // SetDefaultDllDirectories(System32 | UserDirs), and so always from System32. The C# apps got this for free (.NET loads
    // them late); without it GPUI meets DXVK, which has no CreateSwapChainForComposition.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        for dll in ["d3d11.dll", "dxgi.dll", "dcomp.dll", "d3dcompiler_47.dll"] {
            println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}");
        }
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
    }
    // Under `dx serve --hot-patch` (the hot-reload feature) dx embeds window resources of its own, and a second icon
    // resource fails the link ("duplicate resource"): the hot-patch build goes without Apex's icon.
    if std::env::var_os("CARGO_FEATURE_HOT_RELOAD").is_some() {
        return;
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let icon = manifest.join("../../../Apex.Editor/Assets/apex.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let Some(out) = std::env::var_os("OUT_DIR").map(PathBuf::from) else {
        return;
    };
    // The script names the icon by absolute path, so it's written beside the build output rather than kept in the tree.
    let icon = icon.canonicalize().unwrap_or(icon);
    let script = out.join("apex.rc");
    let line = format!("1 ICON \"{}\"\n", icon.display().to_string().trim_start_matches(r"\\?\").replace('\\', "\\\\"));
    if std::fs::write(&script, line).is_err() {
        println!("cargo:warning=couldn't write {}; the exe will have no icon", script.display());
        return;
    }
    if let Err(error) = embed_resource::compile(&script, embed_resource::NONE).manifest_optional() {
        println!("cargo:warning=couldn't embed the app icon: {error}");
    }
}
