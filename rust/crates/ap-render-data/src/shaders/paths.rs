//! Path helpers with .NET's Windows meanings (`Path.GetFullPath`, `Path.IsPathRooted`, `Path.GetRelativePath`), so
//! the paths a `_deps` file records match what the C# wrote.

use std::path::{Component, Path, PathBuf};

use ap_gdf::ci::eq_ignore_case;

/// `Path.GetFullPath`: absolute, with `.` and `..` resolved. A path that can't be made absolute is kept.
pub(crate) fn full_path(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `Path.IsPathRooted`: a root (`\x`), a drive (`C:`), or a UNC prefix.
pub(crate) fn is_rooted(path: &str) -> bool {
    let p = Path::new(path);
    p.has_root() || matches!(p.components().next(), Some(Component::Prefix(_)))
}

/// `Path.GetRelativePath(root, path)` with `\` separators, comparing names case-insensitively as Windows does: `.` for
/// the same folder, `..` steps out of `root`, and `path` itself when the two share no root.
pub(crate) fn relative(root: &Path, path: &Path) -> String {
    let (root, path) = (full_path(root), full_path(path));
    let names = |p: &Path| -> Vec<String> {
        p.components().filter(|c| !matches!(c, Component::CurDir)).map(|c| c.as_os_str().to_string_lossy().into_owned()).collect()
    };
    let (r, p) = (names(&root), names(&path));
    let common = r.iter().zip(&p).take_while(|(a, b)| eq_ignore_case(a, b)).count();
    if common == 0 {
        return path.to_string_lossy().into_owned();
    }
    let mut parts: Vec<String> = std::iter::repeat_n("..".to_owned(), r.len() - common).collect();
    parts.extend(p[common..].iter().cloned());
    if parts.is_empty() { ".".to_owned() } else { parts.join("\\") }
}
