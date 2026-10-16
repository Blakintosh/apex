//! Steam: the registry values that say where it is, and the library folders its `libraryfolders.vdf` lists.

use std::path::PathBuf;

use crate::text::normalize;

/// The Steam registry values detection starts from, read once. Unset or blank values are `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteamRegistry {
    /// `HKCU\Software\Valve\Steam\SteamPath`, usually `c:/program files (x86)/steam` with forward slashes.
    pub user_steam_path: Option<String>,
    /// `HKLM\SOFTWARE\WOW6432Node\Valve\Steam\InstallPath`.
    pub machine_install_path: Option<String>,
}

impl SteamRegistry {
    /// Reads both values from this machine. A missing key, a missing value and an access error all read as `None`.
    #[must_use]
    pub fn from_system() -> Self {
        read_registry()
    }
}

#[cfg(windows)]
fn read_registry() -> SteamRegistry {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let read = |hive, key: &str, name: &str| {
        RegKey::predef(hive).open_subkey(key).ok()?.get_value::<String, _>(name).ok().filter(|v| !v.is_empty())
    };
    SteamRegistry {
        user_steam_path: read(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
        machine_install_path: read(HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
    }
}

#[cfg(not(windows))]
fn read_registry() -> SteamRegistry {
    SteamRegistry::default()
}

/// The library folders a `libraryfolders.vdf` lists, in either format, in file order (C# `ParseLibraryFolders`).
///
/// A pair counts when a line, after any leading whitespace, is `"path"` (today's file, inside a numbered block) or
/// `"<digits>"` (before mid-2021, directly under `LibraryFolders`), then spaces or tabs, then a quoted value. `\\`
/// becomes `\`; the path is made a full path, so a relative value is taken from the working directory. The key
/// `path` is case-sensitive and a value may run over a line break, as the C# regular expression allows. The
/// `"<app id>" "<size>"` pairs of an `apps` block match the numbered form as well and come out as folders under the
/// working directory, as in C#.
#[must_use]
pub fn parse_library_folders(vdf: &str) -> Vec<PathBuf> {
    let mut libraries = Vec::new();
    let mut resume = 0;
    for start in line_starts(vdf) {
        if start < resume {
            continue;
        }
        if let Some((value, end)) = match_pair(vdf, start) {
            resume = end;
            if let Some(path) = normalize(&value.replace(r"\\", r"\")).filter(|p| p.is_absolute()) {
                libraries.push(path);
            }
        }
    }
    libraries
}

/// Offsets where a line starts (the start, and just after each LF), which is where `^` matches in multiline mode.
fn line_starts(text: &str) -> impl Iterator<Item = usize> + '_ {
    std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1))
}

/// `^\s*"(?:path|\d+)"[ \t]+"([^"]+)"` at `start`: the value and where the match ends.
fn match_pair(text: &str, start: usize) -> Option<(&str, usize)> {
    let rest = text[start..].trim_start();
    let rest = rest.strip_prefix('"')?;
    let key_end = rest.find('"')?;
    let key = &rest[..key_end];
    let numbered = !key.is_empty() && key.chars().all(|c| c.is_ascii_digit());
    if key != "path" && !numbered {
        return None;
    }
    let rest = &rest[key_end + 1..];
    let gap = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    if gap == 0 {
        return None;
    }
    let rest = rest[gap..].strip_prefix('"')?;
    let value_end = rest.find('"').filter(|&e| e > 0)?;
    let end = text.len() - rest.len() + value_end + 1;
    Some((&rest[..value_end], end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_current_format() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t\t\"label\"\t\t\"\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"I:\\\\SteamLibrary\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"311210\"\t\t\"1\"\n\t\t}\n\t}\n}\n";
        assert_eq!(
            parse_library_folders(vdf),
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"I:\SteamLibrary"),
                // `"311210" "1"` in an apps block reads as a numbered entry too, and `1` is a full path from the
                // working directory. The C# keeps it as well; it is a candidate that never holds an install.
                normalize("1").unwrap(),
            ]
        );
    }

    #[test]
    fn reads_the_pre_2021_format() {
        let vdf = "\"LibraryFolders\"\r\n{\r\n\t\"TimeNextStatsReport\"\t\t\"1\"\r\n\t\"ContentStatsID\"\t\t\"2\"\r\n\t\"1\"\t\t\"D:\\\\Lib\"\r\n\t\"2\"\t\t\"E:\\\\Games\\\\Steam\\\\\"\r\n}\r\n";
        assert_eq!(parse_library_folders(vdf), vec![PathBuf::from(r"D:\Lib"), PathBuf::from(r"E:\Games\Steam")]);
    }

    #[test]
    fn a_key_needs_blanks_before_its_value_and_must_be_path_or_a_number() {
        let vdf = "  \"Path\" \"C:\\\\a\"\n\"label\" \"C:\\\\b\"\n\"1\"\"C:\\\\c\"\n\"2\" \"\"\n\"3\" \"C:\\\\d\"";
        assert_eq!(parse_library_folders(vdf), vec![PathBuf::from(r"C:\d")]);
    }

    #[test]
    fn a_pair_that_is_not_at_the_start_of_a_line_is_not_read() {
        assert!(parse_library_folders("{ \"path\" \"C:\\\\a\" }").is_empty());
    }
}
