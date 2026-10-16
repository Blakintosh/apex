//! The development safety net for the save path (C# `WriteGuard`). When `APEX_WRITE_ROOT` names one or more folders
//! (separated by `;`), every file the save path writes, renames, replaces or deletes must sit inside one of them, or
//! the operation is refused before anything is touched. The harness and every test set it to their temp folder, so no
//! test can write under the BO3 install even by mistake. Unset (the app as users run it), it allows everything.

use std::path::{MAIN_SEPARATOR, Path};

use crate::text::{fold_key, full_path, trim_separator};

/// The environment variable that holds the allowed folders.
pub const WRITE_ROOT_VARIABLE: &str = "APEX_WRITE_ROOT";

/// A write was refused because it is outside every allowed folder.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Refusing to write {path}: APEX_WRITE_ROOT allows writes only under {roots}.")]
pub struct WriteOutsideRoot {
    /// The full path that was refused.
    pub path: String,
    /// The variable's value as set.
    pub roots: String,
}

/// The allowed folders, parsed once from the variable's value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteGuard {
    /// The raw value, when the variable is set and not empty.
    value: Option<String>,
    /// Each allowed folder as a separator-terminated, case-folded prefix.
    prefixes: Vec<Vec<u16>>,
}

impl WriteGuard {
    /// A guard for the variable's value (`None` or empty allows everything).
    ///
    /// Entries are split on `;`, trimmed and made full paths; blank entries are dropped, so a value with nothing
    /// usable in it (`;`) allows no write at all. Each folder is matched as a text prefix ending in a separator, so the
    /// folder itself is not writable as a file, and a drive root (`D:\`, which already ends in one) never matches.
    #[must_use]
    pub fn new(value: Option<&str>) -> Self {
        let Some(value) = value.filter(|v| !v.is_empty()) else {
            return Self::default();
        };
        let prefixes = value
            .split(';')
            .map(str::trim)
            .filter(|raw| !raw.is_empty())
            .filter_map(full_path)
            .map(|root| {
                let mut prefix = trim_separator(root).to_string_lossy().into_owned();
                prefix.push(MAIN_SEPARATOR);
                fold_key(&prefix)
            })
            .collect();
        Self { value: Some(value.to_owned()), prefixes }
    }

    /// A guard for `APEX_WRITE_ROOT` as this process has it.
    #[must_use]
    pub fn from_system() -> Self {
        Self::new(std::env::var(WRITE_ROOT_VARIABLE).ok().as_deref())
    }

    /// Whether any folder restricts writes.
    #[must_use]
    pub fn is_restricted(&self) -> bool {
        self.value.is_some()
    }

    /// Passes when `path` is inside an allowed folder (compared ignoring case) or nothing is restricted.
    ///
    /// # Errors
    /// [`WriteOutsideRoot`] when it is outside every allowed folder; the caller must not touch the disk.
    pub fn check(&self, path: &Path) -> Result<(), WriteOutsideRoot> {
        let Some(roots) = &self.value else {
            return Ok(());
        };
        let full = full_path(&path.to_string_lossy());
        let text = full.as_deref().unwrap_or(path).to_string_lossy().into_owned();
        let key = fold_key(&text);
        if full.is_some() && self.prefixes.iter().any(|prefix| key.starts_with(prefix)) {
            return Ok(());
        }
        Err(WriteOutsideRoot { path: text, roots: roots.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_or_empty_allows_everything() {
        for guard in [WriteGuard::new(None), WriteGuard::new(Some(""))] {
            assert!(!guard.is_restricted());
            assert!(guard.check(Path::new(r"C:\anywhere\a.gdt")).is_ok());
        }
    }

    #[test]
    fn a_write_must_sit_under_one_of_the_roots() {
        let guard = WriteGuard::new(Some(r"C:\Temp\one; D:\two\ ;;"));
        assert!(guard.check(Path::new(r"C:\Temp\one\a.gdt")).is_ok());
        assert!(guard.check(Path::new(r"c:\temp\ONE\deep\er\a.gdt")).is_ok());
        assert!(guard.check(Path::new(r"D:\two\a.gdt")).is_ok());
        assert!(guard.check(Path::new(r"C:\Temp\one\..\other\a.gdt")).is_err());
        let err = guard.check(Path::new(r"C:\Games\BO3\source_data\a.gdt")).unwrap_err();
        assert_eq!(
            err.to_string(),
            r"Refusing to write C:\Games\BO3\source_data\a.gdt: APEX_WRITE_ROOT allows writes only under C:\Temp\one; D:\two\ ;;."
        );
    }

    #[test]
    fn a_root_is_a_text_prefix_ending_in_a_separator() {
        let guard = WriteGuard::new(Some(r"C:\Temp\one"));
        // The folder itself, and a sibling that merely starts with the same letters, are outside it.
        assert!(guard.check(Path::new(r"C:\Temp\one")).is_err());
        assert!(guard.check(Path::new(r"C:\Temp\one2\a.gdt")).is_err());
        assert!(guard.check(Path::new(r"C:\Temp\one\a.gdt")).is_ok());
    }

    #[test]
    fn a_value_with_no_usable_root_allows_nothing() {
        let guard = WriteGuard::new(Some(" ; ;"));
        assert!(guard.is_restricted());
        assert!(guard.check(Path::new(r"C:\Temp\a.gdt")).is_err());
    }

    #[test]
    fn a_drive_root_never_matches() {
        // C# appends a separator to a root that already ends in one: `D:\\`, which no full path starts with.
        let guard = WriteGuard::new(Some(r"D:\"));
        assert!(guard.check(Path::new(r"D:\a.gdt")).is_err());
    }
}
