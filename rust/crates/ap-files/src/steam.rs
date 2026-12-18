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

/// The library folders a `libraryfolders.vdf` lists, in either format, in file order.
///
/// Fixed from 0.4.4, which took any line `"<digits>" "<value>"` as a library: the `"<app id>" "<size>"` pairs of an
/// `apps` block came out as folders under the working directory. The file is now read as a tree of quoted keys, values
/// and braces. A library is the value of a `"path"` key directly inside a numbered block (today's file), or a numeric
/// key directly under the top-level block whose value is itself a rooted path (before mid-2021: `"1" "D:\Lib"`).
/// Nothing inside a nested block such as `apps` counts. `\` becomes `\`; a `path` value is made a full path, so a
/// relative one is taken from the working directory. `//` comments are skipped; keys are case-sensitive.
#[must_use]
pub fn parse_library_folders(vdf: &str) -> Vec<PathBuf> {
    let mut libraries = Vec::new();
    // The key of each block we are inside, outermost first (the top-level block's own key is first).
    let mut stack: Vec<String> = Vec::new();
    let mut pending: Option<String> = None;
    for token in tokens(vdf) {
        match token {
            Token::Text(text) => match pending.take() {
                None => pending = Some(text),
                Some(key) => {
                    if let Some(path) = library_pair(&stack, &key, &text) {
                        libraries.push(path);
                    }
                }
            },
            Token::Open => stack.push(pending.take().unwrap_or_default()),
            Token::Close => {
                pending = None;
                stack.pop();
            }
        }
    }
    libraries
}

/// The library a `key`/`value` pair names inside the blocks `stack`, if it names one.
fn library_pair(stack: &[String], key: &str, value: &str) -> Option<PathBuf> {
    let numbered = |k: &str| !k.is_empty() && k.bytes().all(|c| c.is_ascii_digit());
    let path = value.replace(r"\\", r"\");
    let wanted = match stack {
        [_, block] => key == "path" && numbered(block),
        [_] => numbered(key) && is_rooted(&path),
        _ => false,
    };
    if !wanted || value.is_empty() {
        return None;
    }
    normalize(&path).filter(|p| p.is_absolute())
}

/// A drive path (`D:\x`, `D:/x`), a UNC path, or a path from a root (`/x`, `\x`).
fn is_rooted(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with(['\\', '/']) || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

enum Token {
    Text(String),
    Open,
    Close,
}

/// The quoted strings and braces of a VDF text. A backslash keeps the character after it inside the string (so
/// `\"` does not end it); other characters, line breaks included, are kept as written.
fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => out.push(Token::Open),
            '}' => out.push(Token::Close),
            '/' if chars.peek() == Some(&'/') => {
                for next in chars.by_ref() {
                    if next == '\n' {
                        break;
                    }
                }
            }
            '"' => {
                let mut value = String::new();
                while let Some(next) = chars.next() {
                    match next {
                        '"' => break,
                        '\\' => {
                            value.push('\\');
                            if let Some(escaped) = chars.next() {
                                value.push(escaped);
                            }
                        }
                        other => value.push(other),
                    }
                }
                out.push(Token::Text(value));
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_current_format() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\Program Files (x86)\\Steam\"\n\t\t\"label\"\t\t\"\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"I:\\SteamLibrary\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"311210\"\t\t\"1\"\n\t\t}\n\t}\n}\n";
        assert_eq!(
            parse_library_folders(vdf),
            vec![PathBuf::from(r"C:\Program Files (x86)\Steam"), PathBuf::from(r"I:\SteamLibrary")]
        );
    }

    #[test]
    fn ap_files_fix_app_entries_are_not_libraries() {
        // Both formats, each with an `apps` block of `"<app id>" "<size>"` pairs (and a stray path-like pair in it).
        let new = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\Steam\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"311210\"\t\t\"1\"\n\t\t\t\"7\"\t\t\"E:\\NotALibrary\"\n\t\t\t\"path\"\t\t\"F:\\Nor\"\n\t\t}\n\t}\n}\n";
        assert_eq!(parse_library_folders(new), vec![PathBuf::from(r"C:\Steam")]);
        let old = "\"LibraryFolders\"\n{\n\t\"TimeNextStatsReport\"\t\t\"1\"\n\t\"1\"\t\t\"D:\\Lib\"\n\t\"2\"\t\t\"3\"\n\t\"apps\"\n\t{\n\t\t\"311210\"\t\t\"D:\\Inside\"\n\t}\n\t\"3\"\t\t\"E:/Games/Steam\"\n}\n";
        assert_eq!(parse_library_folders(old), vec![PathBuf::from(r"D:\Lib"), PathBuf::from(r"E:\Games\Steam")]);
    }

    #[test]
    fn reads_the_pre_2021_format() {
        let vdf = "\"LibraryFolders\"\r\n{\r\n\t\"TimeNextStatsReport\"\t\t\"1\"\r\n\t\"ContentStatsID\"\t\t\"2\"\r\n\t\"1\"\t\t\"D:\\Lib\"\r\n\t\"2\"\t\t\"E:\\Games\\Steam\\\\\"\r\n}\r\n";
        assert_eq!(parse_library_folders(vdf), vec![PathBuf::from(r"D:\Lib"), PathBuf::from(r"E:\Games\Steam")]);
    }

    #[test]
    fn a_key_must_be_path_in_a_numbered_block_or_a_number_with_a_rooted_value() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"Path\"\t\"C:\\a\"\n\t\t\"label\"\t\"C:\\b\"\n\t\t\"path\"\t\"\"\n\t\t\"path\"\t\"C:\\d\"\n\t}\n\t\"2\"\t\"\"\n\t\"3\"\t\"C:\\e\"\n}\n// \"4\" \"C:\\comment\"\n";
        assert_eq!(parse_library_folders(vdf), vec![PathBuf::from(r"C:\d"), PathBuf::from(r"C:\e")]);
    }

    #[test]
    fn a_pair_outside_any_block_is_not_read() {
        assert!(parse_library_folders("\"path\" \"C:\\a\"").is_empty());
        assert!(parse_library_folders("").is_empty());
    }
}
