//! Embeds `assets/apex.ico` as icon resource 1: Explorer shows it for the exe, and GPUI loads that resource for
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
    let icon = manifest.join("assets/apex.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let Some(out) = std::env::var_os("OUT_DIR").map(PathBuf::from) else {
        return;
    };
    // The script names the icon by absolute path, so it's written beside the build output rather than kept in the tree.
    let icon = icon.canonicalize().unwrap_or(icon);
    let script = out.join("apex.rc");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_owned());
    let major = std::env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_else(|_| "0".to_owned());
    let minor = std::env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_else(|_| "0".to_owned());
    let patch = std::env::var("CARGO_PKG_VERSION_PATCH").unwrap_or_else(|_| "0".to_owned());
    let rc = format!(
        concat!(
            "1 ICON \"{icon}\"\n",
            "1 VERSIONINFO\n",
            "FILEVERSION {major},{minor},{patch},0\n",
            "PRODUCTVERSION {major},{minor},{patch},0\n",
            "FILEFLAGSMASK 0x3fL\n",
            "FILEFLAGS 0x0L\n",
            "FILEOS 0x40004L\n",
            "FILETYPE 0x1L\n",
            "FILESUBTYPE 0x0L\n",
            "BEGIN\n",
            "  BLOCK \"StringFileInfo\"\n",
            "  BEGIN\n",
            "    BLOCK \"040904b0\"\n",
            "    BEGIN\n",
            "      VALUE \"FileDescription\", \"Apex - Black Ops III Asset Property Editor\\0\"\n",
            "      VALUE \"FileVersion\", \"{version}.0\\0\"\n",
            "      VALUE \"InternalName\", \"Apex\\0\"\n",
            "      VALUE \"LegalCopyright\", \"GPL-3.0-only\\0\"\n",
            "      VALUE \"OriginalFilename\", \"Apex.exe\\0\"\n",
            "      VALUE \"ProductName\", \"Apex\\0\"\n",
            "      VALUE \"ProductVersion\", \"{version}\\0\"\n",
            "    END\n",
            "  END\n",
            "  BLOCK \"VarFileInfo\"\n",
            "  BEGIN\n",
            "    VALUE \"Translation\", 0x0409, 1200\n",
            "  END\n",
            "END\n",
        ),
        icon = icon.display().to_string().trim_start_matches(r"\\?\").replace('\\', "\\\\"),
        major = major,
        minor = minor,
        patch = patch,
        version = version,
    );
    if std::fs::write(&script, rc).is_err() {
        println!("cargo:warning=couldn't write {}; the exe will have no icon or version info", script.display());
        return;
    }
    if let Err(error) = embed_resource::compile(&script, embed_resource::NONE).manifest_optional() {
        println!("cargo:warning=couldn't embed the app icon: {error}");
    }
}
