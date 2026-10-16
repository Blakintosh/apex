//! Paths a manifest names: the preview module inside the extension's folder (C# `ExtensionLoader.CheckModulePath`) and
//! a consumer's file inside the install (C# `ExtensionConsumerProbe.Resolve`). A path is refused for what it says
//! (`..`, a drive, a stream, a wildcard, a control or direction character) before anything on disk is asked; the module
//! path is then walked for junctions and symbolic links, which could point anywhere.

use std::io;
use std::path::{Path, PathBuf};

use crate::json::utf16_len;
use crate::text::hidden;

/// Whether `path` exists and is a junction or symbolic link (a reparse point). `Ok(false)` when it isn't there.
pub fn is_link(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(m) => Ok(reparse(&m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(windows)]
fn reparse(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn reparse(m: &std::fs::Metadata) -> bool {
    m.file_type().is_symlink()
}

fn parts(relative: &str) -> impl Iterator<Item = &str> {
    relative.split(['\\', '/'])
}

/// Where a module path lands inside `folder`, its separators made Windows'.
pub(crate) fn module_full_path(folder: &Path, module: &str) -> PathBuf {
    let mut p = folder.to_path_buf();
    for part in parts(module) {
        p.push(part);
    }
    p
}

/// Why `module` can't name a module inside `folder`, or `None` when it can: a relative path ending in `.dll` that
/// stays in the folder, with no `..`, drive, stream (`:`) or wildcard, and no junction or symbolic link on the way, the
/// folder itself included. Checked when the manifest is read and again just before loading.
pub fn check_module_path(folder: &Path, module: &str) -> Option<&'static str> {
    if module.is_empty() || utf16_len(module) > 260 {
        return Some("isn't a usable path");
    }
    if module.contains(['*', '?', '"', '<', '>', '|', ':']) || module.chars().any(|c| hidden(c, false)) {
        return Some("has characters a file path can't hold");
    }
    if module.starts_with(['\\', '/']) {
        return Some("must be a path inside the extension's folder, not an absolute one");
    }
    if parts(module).any(|p| p.is_empty() || p.trim_matches('.').is_empty() || p.ends_with('.') || p.ends_with(' ')) {
        return Some("must stay inside the extension's folder (no '..' or empty parts)");
    }
    let b = module.as_bytes();
    if b.len() < 4 || !b[b.len() - 4..].eq_ignore_ascii_case(b".dll") {
        return Some("must be a .dll");
    }
    let Ok(root) = std::path::absolute(folder) else { return Some("isn't a usable path") };
    let full = module_full_path(&root, module);
    if !full.starts_with(&root) || full == root {
        return Some("must stay inside the extension's folder");
    }
    // Every part from the extension's folder down that exists, the file included: none may be a reparse point.
    let mut p = full.as_path();
    loop {
        match is_link(p) {
            Ok(true) => return Some("goes through a junction or symbolic link, which Apex doesn't follow for modules"),
            Ok(false) => {}
            Err(_) => return Some("can't be checked"),
        }
        if p == root {
            return None;
        }
        match p.parent() {
            Some(parent) if parent.starts_with(&root) => p = parent,
            _ => return None,
        }
    }
}

/// The path of `relative` inside `root`; `None` when it would leave it (absolute, `..`, a drive, a stream, a trailing
/// dot or space, a control character).
pub fn resolve_in(root: &Path, relative: &str) -> Option<PathBuf> {
    if relative.is_empty()
        || relative.starts_with(['\\', '/'])
        || relative.contains(':')
        || relative.chars().any(char::is_control)
    {
        return None;
    }
    let mut out = root.to_path_buf();
    for p in parts(relative) {
        if p.is_empty() || p == "." || p == ".." || p.trim_end_matches([' ', '.']).len() != p.len() {
            return None;
        }
        out.push(p);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_paths_that_leave_the_folder_are_refused() {
        let folder = Path::new(r"C:\no\such\ext");
        for bad in [
            r"..\sim-fixture.dll",
            "sub/../../x.dll",
            r"C:\Windows\System32\kernel32.dll",
            r"\\server\share\x.dll",
            r"\x.dll",
            "C:x.dll",
            "x.dll:stream",
            "x.exe",
            "",
            "a/./b.dll",
            "x.dll.",
            "*.dll",
            "sub//x.dll",
            "x.dll ",
            "x\u{202E}lld.exe.dll",
            "bin\u{200B}\\sim.dll",
            "sim\u{7}.dll",
        ] {
            assert!(check_module_path(folder, bad).is_some(), "{bad:?} accepted");
        }
        assert_eq!(check_module_path(folder, "bin/sim.dll"), None);
        assert_eq!(module_full_path(folder, "bin/sim.dll"), PathBuf::from(r"C:\no\such\ext\bin\sim.dll"));
    }

    #[test]
    fn consumer_paths_stay_in_the_install() {
        let root = Path::new(r"C:\bo3");
        for bad in ["../x", "a/../../x", "C:/x", "/x", "bin/x.dll.", "bin/x.dll:s", ""] {
            assert_eq!(resolve_in(root, bad), None, "{bad}");
        }
        assert_eq!(resolve_in(root, r"bin\hook.dll"), Some(PathBuf::from(r"C:\bo3\bin\hook.dll")));
        assert_eq!(resolve_in(root, "bin/hook.dll"), Some(PathBuf::from(r"C:\bo3\bin\hook.dll")));
    }
}
