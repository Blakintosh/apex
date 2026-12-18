//! What a module file would pull into Apex besides itself, read from its bytes before Windows sees them (C#
//! `ModuleImage`, AP-EXT-18). Consent is given for one file's hash, so a module may need nothing but Windows: every DLL
//! it imports, delay-loaded ones too, must be an API set (`api-…`, `ext-…`), a KnownDLL, or a file of that name in
//! System32 (the only folder the load searches); and it may carry no side-by-side manifest naming files or assemblies.
//! A DLL a module loads by itself at run time can't be seen here: consent is the only gate for that.

use std::collections::HashSet;
use std::path::PathBuf;

use ap_gdf::ci::fold;

const PE32_PLUS: u16 = 0x20B;
const AMD64: u16 = 0x8664;
const IMPORT_DIRECTORY: usize = 1;
const RESOURCE_DIRECTORY: usize = 2;
const DELAY_IMPORT_DIRECTORY: usize = 13;
const MANIFEST_RESOURCE: u32 = 24;

/// More than any real module has: a table this long is damage, not imports.
const MAX_ENTRIES: usize = 4096;

/// The image is damaged (a read past its end, an address in no section, a table too long).
#[derive(Debug)]
struct Damaged;

type R<T> = Result<T, Damaged>;

fn u16_at(image: &[u8], at: i64) -> R<u16> {
    let at = usize::try_from(at).map_err(|_| Damaged)?;
    let b = image.get(at..at.checked_add(2).ok_or(Damaged)?).ok_or(Damaged)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(image: &[u8], at: i64) -> R<u32> {
    let at = usize::try_from(at).map_err(|_| Damaged)?;
    let b = image.get(at..at.checked_add(4).ok_or(Damaged)?).ok_or(Damaged)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn u64_at(image: &[u8], at: i64) -> R<u64> {
    Ok(u64::from(u32_at(image, at)?) | (u64::from(u32_at(image, at + 4)?) << 32))
}

/// What the image imports and its manifest's text.
struct Contents {
    imports: Vec<String>,
    manifest: Option<String>,
}

/// The section table: RVAs to file offsets, and the data directories.
struct Map {
    section_count: u16,
    sections: i64,
    directory_count: u32,
    optional: i64,
}

impl Map {
    fn directory(&self, image: &[u8], index: usize) -> R<u32> {
        if (index as u32) < self.directory_count {
            u32_at(image, self.optional + 112 + index as i64 * 8)
        } else {
            Ok(0)
        }
    }

    fn offset(&self, image: &[u8], rva: u32) -> R<i64> {
        for i in 0..i64::from(self.section_count) {
            let s = self.sections + i * 40;
            let address = u32_at(image, s + 12)?;
            let raw_size = u32_at(image, s + 16)?;
            if rva < address || rva - address >= raw_size {
                continue;
            }
            let offset = i64::from(u32_at(image, s + 20)?) + i64::from(rva - address);
            if offset < image.len() as i64 {
                return Ok(offset);
            }
        }
        Err(Damaged)
    }
}

fn ascii(image: &[u8], at: i64) -> R<String> {
    let rest = image.get(usize::try_from(at).map_err(|_| Damaged)?..).ok_or(Damaged)?;
    let end = rest.iter().position(|&b| b == 0).filter(|&e| e <= 260).ok_or(Damaged)?;
    // Latin-1: each byte its own character.
    Ok(rest[..end].iter().map(|&b| char::from(b)).collect())
}

fn add(imports: &mut Vec<String>, name: String) -> R<()> {
    if imports.len() >= MAX_ENTRIES {
        return Err(Damaged);
    }
    imports.push(name);
    Ok(())
}

/// A resource directory's entries: (id, target, is a directory).
fn children(image: &[u8], directory: i64) -> R<Vec<(u32, i64, bool)>> {
    let count = usize::from(u16_at(image, directory + 12)?) + usize::from(u16_at(image, directory + 14)?);
    if count > MAX_ENTRIES {
        return Err(Damaged);
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count as i64 {
        let e = directory + 16 + i * 8;
        let name = u32_at(image, e)?;
        let target = u32_at(image, e + 4)?;
        let id = if name & 0x8000_0000 != 0 { u32::MAX } else { name };
        out.push((id, i64::from(target & 0x7FFF_FFFF), target & 0x8000_0000 != 0));
    }
    Ok(out)
}

/// `None` when it isn't a 64-bit Windows image at all (left to Windows, which refuses it with its own error).
fn read(image: &[u8]) -> R<Option<Contents>> {
    if image.len() < 0x40 || image[0] != b'M' || image[1] != b'Z' {
        return Ok(None);
    }
    let pe = i64::from(u32_at(image, 0x3C)? as i32);
    if pe < 0 || pe > image.len() as i64 - 26 || image.get(pe as usize..pe as usize + 4) != Some(b"PE\0\0") {
        return Ok(None);
    }
    let optional = pe + 24;
    if u16_at(image, pe + 4)? != AMD64 || u16_at(image, optional)? != PE32_PLUS {
        return Ok(None);
    }
    let map = Map {
        section_count: u16_at(image, pe + 6)?,
        sections: optional + i64::from(u16_at(image, pe + 20)?),
        directory_count: u32_at(image, optional + 108)?.min(16),
        optional,
    };
    let image_base = u64_at(image, optional + 24)?;

    let mut imports = Vec::new();
    let import_rva = map.directory(image, IMPORT_DIRECTORY)?;
    if import_rva != 0 {
        let mut at = map.offset(image, import_rva)?;
        loop {
            let name = u32_at(image, at + 12)?;
            if name == 0 && u32_at(image, at)? == 0 && u32_at(image, at + 16)? == 0 {
                break;
            }
            let text = ascii(image, map.offset(image, name)?)?;
            add(&mut imports, text)?;
            at += 20;
        }
    }
    let delay_rva = map.directory(image, DELAY_IMPORT_DIRECTORY)?;
    if delay_rva != 0 {
        let mut at = map.offset(image, delay_rva)?;
        loop {
            let name = u32_at(image, at + 4)?;
            if name == 0 {
                break;
            }
            // An old-style descriptor (attribute bit 0 clear) holds addresses, not RVAs.
            let rva = if u32_at(image, at)? & 1 != 0 { name } else { u64::from(name).wrapping_sub(image_base) as u32 };
            let text = ascii(image, map.offset(image, rva)?)?;
            add(&mut imports, text)?;
            at += 32;
        }
    }

    let mut manifest = None;
    let resource_rva = map.directory(image, RESOURCE_DIRECTORY)?;
    if resource_rva != 0 {
        let root = map.offset(image, resource_rva)?;
        for (kind, type_target, type_is_directory) in children(image, root)? {
            if kind != MANIFEST_RESOURCE || !type_is_directory {
                continue;
            }
            // Every manifest (by id), in every language: whichever Windows picks must pass.
            let mut text = String::new();
            for (_, id_target, id_is_directory) in children(image, root + type_target)? {
                if !id_is_directory {
                    continue;
                }
                for (_, data, data_is_directory) in children(image, root + id_target)? {
                    if data_is_directory {
                        continue;
                    }
                    let at = map.offset(image, u32_at(image, root + data)?)?;
                    let size = i64::from(u32_at(image, root + data + 4)?).min(image.len() as i64 - at);
                    let bytes = image.get(at as usize..(at + size) as usize).ok_or(Damaged)?;
                    text.push_str(&String::from_utf8_lossy(bytes));
                }
            }
            manifest = Some(text);
        }
    }
    Ok(Some(Contents { imports, manifest }))
}

/// A manifest element that makes Windows look for a file or an assembly: `<file` or `<dependency` (any case, an
/// optional namespace prefix, a word boundary after).
fn names_files(manifest: &str) -> bool {
    let b = manifest.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let element_at = |at: usize| {
        ["file", "dependency"].iter().any(|name| {
            let end = at + name.len();
            b.get(at..end).is_some_and(|s| s.eq_ignore_ascii_case(name.as_bytes()))
                && !b.get(end).is_some_and(|&c| word(c))
        })
    };
    for (i, &c) in b.iter().enumerate() {
        if c != b'<' {
            continue;
        }
        let mut j = i + 1;
        while j < b.len() && (b[j] as char).is_ascii_whitespace() {
            j += 1;
        }
        if element_at(j) {
            return true;
        }
        let mut k = j;
        while k < b.len() && word(b[k]) {
            k += 1;
        }
        if k > j && b.get(k) == Some(&b':') && element_at(k + 1) {
            return true;
        }
    }
    false
}

fn printable(name: &str) -> String {
    name.chars().map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect()
}

/// What Windows supplies: its KnownDLLs and its system folder.
pub struct WindowsDlls {
    known: HashSet<String>,
    system: Option<PathBuf>,
}

impl WindowsDlls {
    /// This computer's: the KnownDLLs registry list (unreadable: System32 alone decides) and System32.
    pub fn of_this_computer() -> Self {
        WindowsDlls { known: known_dlls(), system: crate::ffi::system_directory() }
    }

    /// A fixed list (tests).
    pub fn with(known: &[&str], system: Option<PathBuf>) -> Self {
        WindowsDlls { known: known.iter().map(|k| fold(k)).collect(), system }
    }

    /// Whether Windows supplies `name`: an API set, a KnownDLL or a file in System32. A bare file name only.
    pub fn is_windows(&self, name: &str) -> bool {
        const INVALID: &[char] = &['"', '<', '>', '|', ':', '*', '?', '\\', '/'];
        if name.is_empty()
            || name.chars().map(char::len_utf16).sum::<usize>() > 255
            || name.trim_matches('.').is_empty()
            || name.chars().any(|c| INVALID.contains(&c) || (c as u32) < 32)
        {
            return false;
        }
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("api-") || lower.starts_with("ext-") {
            return true;
        }
        self.known.contains(&fold(name)) || self.system.as_ref().is_some_and(|s| s.join(name).is_file())
    }

    /// Why the module can't be loaded as one self-contained file, or `None` when it can.
    pub fn problem(&self, image: &[u8]) -> Option<String> {
        let contents = match read(image) {
            Err(Damaged) => return Some("isn't a well-formed Windows DLL".to_owned()),
            Ok(None) => return None,
            Ok(Some(c)) => c,
        };
        if contents.manifest.as_deref().is_some_and(names_files) {
            return Some(
                "carries a side-by-side manifest that names other files; a module must be one self-contained DLL"
                    .to_owned(),
            );
        }
        contents.imports.iter().find(|n| !self.is_windows(n)).map(|n| {
            format!(
                "needs {}, which isn't part of Windows; a module must be one self-contained DLL (link the C runtime \
                 statically, /MT)",
                printable(n)
            )
        })
    }
}

/// The DLL names the image imports, plain and delay-loaded (`None` when it isn't a 64-bit image or is damaged).
pub fn imports(image: &[u8]) -> Option<Vec<String>> {
    read(image).ok().flatten().map(|c| c.imports)
}

#[cfg(windows)]
fn known_dlls() -> HashSet<String> {
    use winreg::RegKey;
    use winreg::enums::HKEY_LOCAL_MACHINE;
    let mut set = HashSet::new();
    let path = r"SYSTEM\CurrentControlSet\Control\Session Manager\KnownDLLs";
    if let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(path) {
        for (name, _) in key.enum_values().flatten() {
            if let Ok(dll) = key.get_value::<String, _>(&name) {
                set.insert(fold(&dll));
            }
        }
    }
    set
}

#[cfg(not(windows))]
fn known_dlls() -> HashSet<String> {
    HashSet::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests_that_name_files() {
        assert!(names_files("<assembly><dependency><x/></dependency></assembly>"));
        assert!(names_files("< asmv3:file name='a.dll'/>"));
        assert!(names_files("<FILE name='x'/>"));
        assert!(!names_files("<assembly><trustInfo/></assembly>"));
        assert!(!names_files("<filename/>"));
    }

    #[test]
    fn not_an_image_is_left_to_windows_and_damage_is_said() {
        let w = WindowsDlls::with(&[], None);
        assert_eq!(w.problem(b"not a module"), None);
        let mut torn = vec![0u8; 0x80];
        torn[0] = b'M';
        torn[1] = b'Z';
        torn[0x3C] = 0x40;
        torn[0x40..0x44].copy_from_slice(b"PE\0\0");
        torn[0x44..0x46].copy_from_slice(&AMD64.to_le_bytes());
        torn[0x58..0x5A].copy_from_slice(&PE32_PLUS.to_le_bytes());
        assert_eq!(w.problem(&torn).as_deref(), Some("isn't a well-formed Windows DLL"));
    }
}
