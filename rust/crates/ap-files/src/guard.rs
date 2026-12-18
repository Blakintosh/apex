//! The development safety net for the save path (C# `WriteGuard`). When `APEX_WRITE_ROOT` names one or more folders
//! (separated by `;`), every file the save path writes, renames, replaces or deletes must sit inside one of them, or
//! the operation is refused before anything is touched. The harness and every test set it to their temp folder, so no
//! test can write under the BO3 install even by mistake. Unset (the app as users run it), it allows everything.
//!
//! Fixed from 0.4.4, which matched a root as a text prefix with a separator appended: a drive root (`D:\`) became
//! `D:\\` and never matched, the root folder itself was refused, and a value with no usable entry (`;`) refused every
//! write. Roots are now normalised (trimmed, trailing separators dropped, a drive root kept) and a path is allowed
//! when it equals a root or lies inside one, compared component by component ignoring case, so `C:\Temp\one2` is not
//! inside `C:\Temp\one`. A value whose entries are all blank (`;`, a space) counts as unset: it restricts nothing, as
//! an empty value does.

use std::path::{Component, Path};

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
    /// The raw value, when the variable is set and has at least one entry.
    value: Option<String>,
    /// Each allowed folder as its case-folded path components.
    roots: Vec<Vec<Vec<u16>>>,
}

/// A full path as case-folded components (`D:`, the root, `Games`, ...).
fn folded_components(path: &Path) -> Vec<Vec<u16>> {
    path.components()
        .map(|c| match c {
            Component::RootDir => vec![u16::from(b'\\')],
            other => fold_key(&other.as_os_str().to_string_lossy()),
        })
        .collect()
}

impl WriteGuard {
    /// A guard for the variable's value (`None`, empty, or only blank entries allows everything).
    ///
    /// Entries are split on `;`, trimmed and made full paths; blank entries are dropped. A path is allowed when it is
    /// a folder listed or inside one, so `D:\` allows the whole drive and a root folder itself is writable.
    #[must_use]
    pub fn new(value: Option<&str>) -> Self {
        let Some(value) = value.filter(|v| !v.is_empty()) else {
            return Self::default();
        };
        let entries: Vec<&str> = value.split(';').map(str::trim).filter(|raw| !raw.is_empty()).collect();
        if entries.is_empty() {
            return Self::default();
        }
        let roots =
            entries.into_iter().filter_map(full_path).map(|root| folded_components(&trim_separator(root))).collect();
        Self { value: Some(value.to_owned()), roots }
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
        let parts = folded_components(Path::new(&text));
        if full.is_some() && self.roots.iter().any(|root| parts.starts_with(root)) {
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
    fn ap_files_fix_the_root_folder_itself_is_writable_but_not_a_lookalike_sibling() {
        let guard = WriteGuard::new(Some(r"C:\Temp\one"));
        assert!(guard.check(Path::new(r"C:\Temp\one")).is_ok());
        assert!(guard.check(Path::new(r"c:\TEMP\One\")).is_ok());
        assert!(guard.check(Path::new(r"C:\Temp\one\a.gdt")).is_ok());
        assert!(guard.check(Path::new(r"C:\Temp\one2\a.gdt")).is_err());
        assert!(guard.check(Path::new(r"C:\Temp\one2")).is_err());
        assert!(guard.check(Path::new(r"C:\Temp")).is_err());
    }

    #[test]
    fn ap_files_fix_a_drive_root_allows_its_drive() {
        for value in [r"D:\", r" D:\ "] {
            let guard = WriteGuard::new(Some(value));
            assert!(guard.is_restricted());
            assert!(guard.check(Path::new(r"D:\a.gdt")).is_ok(), "{value}");
            assert!(guard.check(Path::new(r"d:\x\y\a.gdt")).is_ok(), "{value}");
            assert!(guard.check(Path::new(r"E:\a.gdt")).is_err(), "{value}");
        }
    }

    #[test]
    fn ap_files_fix_trailing_separators_on_a_root_are_dropped() {
        let guard = WriteGuard::new(Some(r"C:\Temp\one\;D:\two/"));
        assert!(guard.check(Path::new(r"C:\Temp\one\a.gdt")).is_ok());
        assert!(guard.check(Path::new(r"D:\two\a.gdt")).is_ok());
    }

    #[test]
    fn ap_files_fix_a_value_with_no_usable_entry_restricts_nothing() {
        for value in [";", " ; ;", " "] {
            let guard = WriteGuard::new(Some(value));
            assert!(!guard.is_restricted(), "{value:?}");
            assert!(guard.check(Path::new(r"C:\Temp\a.gdt")).is_ok(), "{value:?}");
        }
    }
}
