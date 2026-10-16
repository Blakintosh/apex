//! The zone file a map or mod keeps its asset lines in, and adding a line to it (C# `StockUseViewModel.ZoneFileOf`,
//! `HasLine`, `AppendLine`, AP-LIB-10). A weapon used directly is named in the zone file as `weapon,<name>`; Apex adds
//! that line after the user has confirmed it, never rewrites the rest of the file, and writes in the file's own line
//! ending.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::targets::CloneTarget;

/// The names a mod's zone file is looked for under, in the order the helper reads them: the mode's, then the shared one.
const MOD_ZONES: [&str; 4] = ["zm_mod", "mp_mod", "cp_mod", "core_mod"];

/// The zone file of a map or mod; None when it has none to write to. A map's is `usermaps\<map>\zone_source\<map>.zone`;
/// a mod's is the first of `zm_mod`, `mp_mod`, `cp_mod`, `core_mod`, else the first `.zone` file by name.
pub fn zone_file_of(bo3_root: &Path, target: &CloneTarget) -> Option<PathBuf> {
    if target.kind != "mod" {
        let path = bo3_root.join("usermaps").join(&target.name).join("zone_source").join(format!("{}.zone", target.name));
        return path.is_file().then_some(path);
    }
    let dir = bo3_root.join("mods").join(&target.name).join("zone_source");
    if !dir.is_dir() {
        return None;
    }
    for name in MOD_ZONES {
        let path = dir.join(format!("{name}.zone"));
        if path.is_file() {
            return Some(path);
        }
    }
    let mut zones: Vec<PathBuf> = fs::read_dir(&dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("zone")) && p.is_file())
        .collect();
    zones.sort_by_key(|p| p.to_string_lossy().to_uppercase());
    zones.into_iter().next()
}

/// True when the zone text already has `line` (comments after `//` and case ignored).
pub fn has_line(zone_text: &str, line: &str) -> bool {
    zone_text.split('\n').any(|raw| {
        let code = raw.find("//").map_or(raw, |at| &raw[..at]);
        code.trim().eq_ignore_ascii_case(line)
    })
}

/// The text of a zone file for [`has_line`]: UTF-8, bad bytes replaced.
pub fn read_text(path: &Path) -> std::io::Result<String> {
    Ok(String::from_utf8_lossy(&fs::read(path)?).into_owned())
}

/// Adds `line` after the last line of the zone file, in the file's own line ending; nothing is written when it is
/// already there. Returns whether it was added.
pub fn append_line(path: &Path, line: &str) -> std::io::Result<bool> {
    let bytes = fs::read(path)?;
    let text = String::from_utf8_lossy(&bytes);
    if has_line(&text, line) {
        return Ok(false);
    }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let prefix = if bytes.is_empty() || bytes.last() == Some(&b'\n') { "" } else { newline };
    let mut file = fs::OpenOptions::new().append(true).open(path)?;
    file.write_all(format!("{prefix}{line}{newline}").as_bytes())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn map(name: &str) -> CloneTarget {
        CloneTarget { kind: "usermap".into(), name: name.into(), argument: name.into() }
    }

    fn make(root: &Path, relative: &str, text: &str) -> PathBuf {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn ap_lib_10_a_maps_zone_file_is_its_own_and_a_mods_is_the_first_of_the_modes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let zm = make(root, r"usermaps\zm_guns\zone_source\zm_guns.zone", "");
        assert_eq!(zone_file_of(root, &map("zm_guns")), Some(zm));
        assert_eq!(zone_file_of(root, &map("zm_other")), None);
        let target = CloneTarget { kind: "mod".into(), name: "mymod".into(), argument: "mods/mymod".into() };
        make(root, r"mods\mymod\zone_source\a_first.zone", "");
        let mp = make(root, r"mods\mymod\zone_source\mp_mod.zone", "");
        assert_eq!(zone_file_of(root, &target), Some(mp.clone()), "a mode's zone before any other");
        make(root, r"mods\mymod\zone_source\zm_mod.zone", "");
        assert_eq!(zone_file_of(root, &target).unwrap().file_name().unwrap(), "zm_mod.zone", "zm before mp");
        fs::remove_file(mp).unwrap();
        fs::remove_file(root.join(r"mods\mymod\zone_source\zm_mod.zone")).unwrap();
        assert_eq!(zone_file_of(root, &target).unwrap().file_name().unwrap(), "a_first.zone", "else the first by name");
    }

    #[test]
    fn ap_lib_10_a_line_is_found_ignoring_comments_and_case() {
        let text = "// weapons\r\nweapon,AR_STANDARD // the rifle\r\nxmodel,foo\r\n";
        assert!(has_line(text, "weapon,ar_standard"));
        assert!(!has_line(text, "weapon,foo"));
        assert!(!has_line("// weapon,ar_standard\n", "weapon,ar_standard"), "a commented line is no line");
    }

    #[test]
    fn ap_lib_10_the_line_goes_after_the_last_in_the_files_own_ending_and_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let crlf = make(dir.path(), "a.zone", "a,b\r\nc,d");
        assert!(append_line(&crlf, "weapon,x").unwrap());
        assert_eq!(fs::read_to_string(&crlf).unwrap(), "a,b\r\nc,d\r\nweapon,x\r\n");
        assert!(!append_line(&crlf, "WEAPON,X").unwrap(), "already there");
        assert_eq!(fs::read_to_string(&crlf).unwrap(), "a,b\r\nc,d\r\nweapon,x\r\n");
        let lf = make(dir.path(), "b.zone", "a,b\n");
        assert!(append_line(&lf, "weapon,y").unwrap());
        assert_eq!(fs::read_to_string(&lf).unwrap(), "a,b\nweapon,y\n");
        let empty = make(dir.path(), "c.zone", "");
        assert!(append_line(&empty, "weapon,z").unwrap());
        assert_eq!(fs::read_to_string(&empty).unwrap(), "weapon,z\n");
    }
}
