//! Path and string rules shared by the install, catalog, backup and guard code: the lexical full path C# gets from
//! `Path.GetFullPath`, and ordinal case-insensitive comparison (`StringComparison.OrdinalIgnoreCase`).

use std::cmp::Ordering;
use std::path::{MAIN_SEPARATOR, Component, Path, PathBuf};

/// A full path without its trailing separator, except on a drive or share root (`D:\` stays `D:\`, never the
/// drive-relative `D:`). `None` when `path` is blank or isn't a path. No disk access: `.` and `..` are resolved
/// lexically and a relative path is taken from the working directory (C# `GameEnvironment.Normalize`).
#[must_use]
pub fn normalize(path: &str) -> Option<PathBuf> {
    if path.trim().is_empty() {
        return None;
    }
    full_path(path.trim()).map(trim_separator)
}

/// `Path.GetFullPath`: lexical, no trailing-separator trim. `None` when the text can't be a path.
pub(crate) fn full_path(path: &str) -> Option<PathBuf> {
    if path.contains('\0') {
        return None;
    }
    std::path::absolute(path).ok()
}

/// `Path.TrimEndingDirectorySeparator`: drops one trailing separator unless the path is a root.
pub(crate) fn trim_separator(path: PathBuf) -> PathBuf {
    if path.parent().is_none() {
        return path;
    }
    let text = path.to_string_lossy();
    match text.strip_suffix(['\\', '/']) {
        Some(trimmed) if !trimmed.is_empty() => PathBuf::from(trimmed),
        _ => path,
    }
}

/// One UTF-16 unit upper-cased the way .NET's ordinal ignore-case does: simple per-character mapping, units that
/// aren't a whole character (surrogates) and mappings that grow are left alone.
fn upper_unit(unit: u16) -> u16 {
    let Some(c) = char::from_u32(u32::from(unit)) else {
        return unit;
    };
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(u), None) => u16::try_from(u32::from(u)).unwrap_or(unit),
        _ => unit,
    }
}

/// The sort and equality key of `s` under ordinal ignore-case: its UTF-16 units, upper-cased.
#[must_use]
pub(crate) fn fold_key(s: &str) -> Vec<u16> {
    s.encode_utf16().map(upper_unit).collect()
}

/// `string.Compare(a, b, OrdinalIgnoreCase)`.
#[must_use]
pub(crate) fn cmp_ignore_case(a: &str, b: &str) -> Ordering {
    fold_key(a).cmp(&fold_key(b))
}

/// `Path.GetFileName`, as text ("" for a root).
pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `Path.GetRelativePath(root, path)` with `\` turned into `/`. Both are full paths. When they don't share a drive or
/// share, the full path comes back as it is; outside the root the name starts with `..`.
#[must_use]
pub(crate) fn relative_name(root: &Path, path: &Path) -> String {
    let part = |c: Component<'_>| c.as_os_str().to_string_lossy().into_owned();
    let root_parts: Vec<String> = root.components().map(part).collect();
    let path_parts: Vec<String> = path.components().map(part).collect();
    let common = root_parts
        .iter()
        .zip(&path_parts)
        .take_while(|(a, b)| cmp_ignore_case(a, b) == Ordering::Equal)
        .count();
    if common == 0 {
        return path.to_string_lossy().replace(MAIN_SEPARATOR, "/");
    }
    let mut name: Vec<&str> = vec![".."; root_parts.len() - common];
    name.extend(path_parts[common..].iter().map(String::as_str));
    if name.is_empty() {
        return ".".to_owned();
    }
    name.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_trims_the_trailing_separator_but_keeps_a_root() {
        assert_eq!(normalize(r"C:\a\b\").as_deref(), Some(Path::new(r"C:\a\b")));
        assert_eq!(normalize(r"  C:/a/./b/../c  ").as_deref(), Some(Path::new(r"C:\a\c")));
        assert_eq!(normalize(r"D:\").as_deref(), Some(Path::new(r"D:\")));
        assert_eq!(normalize("   "), None);
        assert_eq!(normalize("a\0b"), None);
    }

    #[test]
    fn ordinal_ignore_case_compares_by_upper_case_units() {
        assert_eq!(cmp_ignore_case("abc", "ABC"), Ordering::Equal);
        // '_' (0x5F) sorts after upper-case letters: the C# order, not a lower-case one.
        assert_eq!(cmp_ignore_case("a_b", "aZb"), Ordering::Greater);
        assert_eq!(cmp_ignore_case("é", "É"), Ordering::Equal);
    }

    #[test]
    fn relative_names_use_forward_slashes() {
        let root = Path::new(r"C:\Games\BO3");
        assert_eq!(relative_name(root, Path::new(r"C:\games\bo3\source_data\a.gdt")), "source_data/a.gdt");
        assert_eq!(relative_name(root, Path::new(r"C:\Games\other\a.gdt")), "../other/a.gdt");
        assert_eq!(relative_name(root, Path::new(r"D:\x\a.gdt")), "D:/x/a.gdt");
    }
}
