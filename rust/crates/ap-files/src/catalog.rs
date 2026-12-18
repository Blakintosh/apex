//! The GDT files of an install, in load priority order (C# `GdtCatalog`): `source_data` root files, then
//! `source_data` subfolders, then the other GDT folders in the order the install lists them, then the
//! (lowest-priority) `model_export` per-model sidecars.
//!
//! The folders are the ones the GDT database (`gdtdb\gdt.db`) indexes, read from the same file it reads
//! ([`DIR_LIST_FILE`]), so Radiant, APE and Apex list the same assets: stock GDTs such as
//! `texture_assets/t7_concrete.gdt`, and map or mod GDTs under `usermaps` and `mods`, live outside `source_data`.
//! Names are relative to the install root with forward slashes, so browser grouping is unambiguous
//! (`source_data/blak_iw9/foo.gdt`).
//!
//! The folder list is not contained to the install, as in C#: an absolute entry, or one that climbs out with `..`,
//! is listed and walked wherever it points (and its files are named relative to the install with leading `..`, or
//! by their full path on another drive).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::install::GameEnvironment;
use crate::text::{cmp_ignore_case, file_name, fold_key, full_path, relative_name, trim_separator};

/// The install's list of GDT folders, one per line, relative to the install (`gdtdb.exe` reads it).
pub const DIR_LIST_FILE: &str = r"bin\converter_gdt_dirs_0.txt";

/// The list the Mod Tools ship in [`DIR_LIST_FILE`], used when the file is missing or unreadable.
pub const DEFAULT_DIRS: [&str; 10] = [
    "aitype",
    "archetypes",
    "model_export",
    "source_data",
    "temp_assets",
    "texture_assets",
    "xanim_export",
    "art_assets",
    "usermaps",
    "mods",
];

/// A discovered `.gdt` file: its absolute path plus a root-relative display name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GdtSource {
    /// The file's full path.
    pub full_path: PathBuf,
    /// Relative to the install root, with forward slashes.
    pub relative_name: String,
}

/// The GDT folders of the install, full paths in load order: `source_data`, the others as [`DIR_LIST_FILE`] lists
/// them, `model_export` last (`xanim_export` just before it). `source_data`, `xanim_export` and `model_export` are
/// always included, a folder may not exist, and a folder is listed once however it is spelled. Empty without an install.
#[must_use]
pub fn gdt_roots(env: &GameEnvironment) -> Vec<PathBuf> {
    env.bo3_root().map(gdt_roots_in).unwrap_or_default()
}

/// [`gdt_roots`] for an install root.
///
/// Blank lines and lines starting `#`, `;` or `//` are skipped; surrounding blanks and quotes are trimmed.
#[must_use]
pub fn gdt_roots_in(root: &Path) -> Vec<PathBuf> {
    let listed = read_dir_list(root);
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<Vec<u16>> = HashSet::new();
    let mut add = |dir: Option<PathBuf>| {
        if let Some(dir) = dir
            && seen.insert(fold_key(&dir.to_string_lossy()))
        {
            dirs.push(dir);
        }
    };

    let source_data = resolve_entry(root, "source_data");
    let model_export = resolve_entry(root, "model_export");
    add(source_data);
    for line in &listed {
        let dir = resolve_entry(root, line);
        let is_model_export = matches!((&dir, &model_export), (Some(d), Some(m)) if same_path(d, m));
        if !is_model_export {
            add(dir);
        }
    }
    add(resolve_entry(root, "xanim_export"));
    add(model_export);
    dirs
}

/// The lines of the folder list, or the built-in default when the file is missing or unreadable.
fn read_dir_list(root: &Path) -> Vec<String> {
    let file = root.join(DIR_LIST_FILE);
    let text = if file.is_file() { fs::read(&file).ok().map(|bytes| decode_text(&bytes)) } else { None };
    match text {
        Some(text) => text.split(['\r', '\n']).map(str::to_owned).collect(),
        None => DEFAULT_DIRS.iter().map(|d| (*d).to_owned()).collect(),
    }
}

/// `File.ReadAllLines`' decoding: UTF-8 (BOM removed) unless a UTF-16 byte-order mark says otherwise.
fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(|p| if le { u16::from_le_bytes(p) } else { u16::from_be_bytes(p) })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, true),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, false),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// One folder-list line as a full path under (or, for an absolute or `..` entry, beside) the install; `None` for a
/// comment, a blank line or a line that isn't a path.
fn resolve_entry(root: &Path, line: &str) -> Option<PathBuf> {
    let entry = line.trim().trim_matches('"');
    if entry.is_empty() || entry.starts_with(['#', ';']) || entry.starts_with("//") {
        return None;
    }
    let entry_path = Path::new(entry);
    let rooted =
        entry_path.has_root() || matches!(entry_path.components().next(), Some(std::path::Component::Prefix(_)));
    let joined = if rooted { entry_path.to_path_buf() } else { root.join(entry_path) };
    full_path(&joined.to_string_lossy()).map(trim_separator)
}

fn same_path(a: &Path, b: &Path) -> bool {
    cmp_ignore_case(&a.to_string_lossy(), &b.to_string_lossy()).is_eq()
}

/// Every `.gdt` of the install in load order (see the module docs). A file under two listed folders (`art_assets`
/// and `art_assets\t6_legacy`) is loaded once, where it first comes. Unreadable folders are skipped. Empty when the
/// install isn't available.
#[must_use]
pub fn enumerate_gdts(env: &GameEnvironment) -> Vec<GdtSource> {
    env.bo3_root().map(enumerate_gdts_in).unwrap_or_default()
}

/// [`enumerate_gdts`] for an install root.
///
/// Order: `source_data` root files (by name, case-insensitive), `source_data` subfolder files (by full path), then
/// each other folder in turn (by full path).
#[must_use]
pub fn enumerate_gdts_in(root: &Path) -> Vec<GdtSource> {
    let roots = gdt_roots_in(root);
    let walks = walk_all(&roots);

    let mut ordered: Vec<PathBuf> = Vec::new();
    for (i, (top, below)) in walks.into_iter().enumerate() {
        let (mut top, mut below) = (top, below);
        if i == 0 {
            top.sort_by(|a, b| cmp_ignore_case(&file_name(a), &file_name(b)));
            below.sort_by(|a, b| cmp_ignore_case(&a.to_string_lossy(), &b.to_string_lossy()));
            ordered.extend(top);
            ordered.extend(below);
        } else {
            top.extend(below);
            top.sort_by(|a, b| cmp_ignore_case(&a.to_string_lossy(), &b.to_string_lossy()));
            ordered.extend(top);
        }
    }

    let mut seen: HashSet<Vec<u16>> = HashSet::new();
    ordered
        .into_iter()
        .filter(|f| seen.insert(fold_key(&f.to_string_lossy())))
        .map(|f| GdtSource { relative_name: relative_name(root, &f), full_path: f })
        .collect()
}

/// For each of `roots`, the `.gdt` files directly in it and those anywhere beneath its subfolders (each `(top, below)`,
/// in no particular order). Nothing for a root that isn't a folder.
///
/// The walk waits on the disk, not the CPU: a cold start spent most of its time here (4.8 s of 6.8 s on a full
/// install, issue #1) walking `model_export` and `xanim_export` one folder at a time. So every folder of every root
/// goes on one queue that a pool of threads drains, each scan adding the subfolders it finds.
fn walk_all(roots: &[PathBuf]) -> Vec<(Vec<PathBuf>, Vec<PathBuf>)> {
    use std::sync::{Condvar, Mutex};

    struct State {
        queue: Vec<(usize, PathBuf, bool)>,
        busy: usize,
        found: Vec<(Vec<PathBuf>, Vec<PathBuf>)>,
    }
    let queue = roots.iter().enumerate().filter(|(_, d)| d.is_dir()).map(|(i, d)| (i, d.clone(), true)).collect();
    let state = Mutex::new(State { queue, busy: 0, found: vec![(Vec::new(), Vec::new()); roots.len()] });
    let wake = Condvar::new();
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get).clamp(4, 16);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut guard = state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                loop {
                    if let Some((root, dir, top)) = guard.queue.pop() {
                        guard.busy += 1;
                        drop(guard);
                        let (files, subdirs) = scan(&dir);
                        guard = state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        guard.busy -= 1;
                        let slot = &mut guard.found[root];
                        if top { slot.0.extend(files) } else { slot.1.extend(files) }
                        guard.queue.extend(subdirs.into_iter().map(|d| (root, d, false)));
                        wake.notify_all();
                    } else if guard.busy == 0 {
                        return;
                    } else {
                        guard = wake.wait(guard).unwrap_or_else(std::sync::PoisonError::into_inner);
                    }
                }
            });
        }
    });
    state.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner).found
}

/// One folder's `.gdt` files and subfolders. An unreadable folder, or an entry that vanished, is skipped. Hidden and
/// system files count; a symbolic link or junction to a folder is not followed.
fn scan(dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    let Ok(entries) = fs::read_dir(dir) else {
        return (files, dirs);
    };
    for entry in entries.filter_map(Result::ok) {
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_dir() {
            dirs.push(path);
        } else if is_gdt_name(&entry.file_name().to_string_lossy()) && (kind.is_file() || path.is_file()) {
            files.push(path);
        }
    }
    (files, dirs)
}

/// Win32 `*.gdt`: the name ends in `.gdt`, in any case. A `.gdtx` doesn't match.
fn is_gdt_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".gdt")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normalize;

    fn tmp() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = normalize(&dir.path().to_string_lossy()).unwrap();
        (dir, path)
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    fn write_list(root: &Path, text: &str) {
        let file = root.join(DIR_LIST_FILE);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn names(root: &Path) -> Vec<String> {
        enumerate_gdts_in(root).into_iter().map(|s| s.relative_name).collect()
    }

    fn rel(root: &Path, dirs: Vec<PathBuf>) -> Vec<String> {
        dirs.iter().map(|d| relative_name(root, d)).collect()
    }

    #[test]
    fn without_a_list_the_defaults_apply_with_source_data_first_and_model_export_last() {
        let (_g, root) = tmp();
        assert_eq!(
            rel(&root, gdt_roots_in(&root)),
            [
                "source_data",
                "aitype",
                "archetypes",
                "temp_assets",
                "texture_assets",
                "xanim_export",
                "art_assets",
                "usermaps",
                "mods",
                "model_export"
            ]
        );
    }

    #[test]
    fn the_list_skips_comments_and_blanks_trims_quotes_and_dedupes_ignoring_case() {
        let (_g, root) = tmp();
        write_list(
            &root,
            "# comment\r\n; another\r\n// third\r\n\r\n  \"texture_assets\"  \r\nTEXTURE_ASSETS\r\nusermaps\\\r\nmodel_export\r\nsource_data\r\nextra/sub\r\n",
        );
        assert_eq!(
            rel(&root, gdt_roots_in(&root)),
            ["source_data", "texture_assets", "usermaps", "extra/sub", "xanim_export", "model_export"]
        );
    }

    #[test]
    fn a_utf8_bom_and_utf16_lists_are_read() {
        let (_g, root) = tmp();
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(b"alpha\nbeta\n");
        let file = root.join(DIR_LIST_FILE);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, &bytes).unwrap();
        assert_eq!(rel(&root, gdt_roots_in(&root))[..3], ["source_data", "alpha", "beta"]);
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend("gamma\n".encode_utf16().flat_map(u16::to_le_bytes));
        fs::write(&file, &utf16).unwrap();
        assert_eq!(rel(&root, gdt_roots_in(&root))[..2], ["source_data", "gamma"]);
    }

    #[test]
    fn a_list_that_cannot_be_read_falls_back_to_the_defaults() {
        let (_g, root) = tmp();
        // A folder where the file should be: File.Exists is false, so the defaults apply.
        fs::create_dir_all(root.join(DIR_LIST_FILE)).unwrap();
        assert_eq!(gdt_roots_in(&root).len(), DEFAULT_DIRS.len());
    }

    #[test]
    fn entries_are_not_contained_to_the_install() {
        let (_g, root) = tmp();
        let outside = tempfile::tempdir().unwrap();
        let abs = normalize(&outside.path().to_string_lossy()).unwrap();
        write_list(&root, &format!("{}\n..\\sibling\n", abs.display()));
        let roots = gdt_roots_in(&root);
        assert_eq!(roots[1], abs);
        assert_eq!(roots[2], root.parent().unwrap().join("sibling"));
        touch(&abs.join("far.gdt"));
        let found = enumerate_gdts_in(&root);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].full_path, abs.join("far.gdt"));
        assert!(!found[0].relative_name.starts_with("source_data"));
    }

    #[test]
    fn files_come_in_load_order_and_gdtx_is_not_a_gdt() {
        let (_g, root) = tmp();
        for f in ["source_data/b.gdt", "source_data/A.GDT", "source_data/c.gdtx", "source_data/zz/inner.gdt"] {
            touch(&root.join(f));
        }
        for f in ["source_data/Alpha/x.gdt", "model_export/m.gdt", "xanim_export/x.gdt", "usermaps/map/u.gdt"] {
            touch(&root.join(f));
        }
        for f in ["texture_assets/t2.gdt", "texture_assets/sub/t1.gdt", "texture_assets/t.txt", "mods/m.gdt"] {
            touch(&root.join(f));
        }
        assert_eq!(
            names(&root),
            [
                "source_data/A.GDT",
                "source_data/b.gdt",
                "source_data/Alpha/x.gdt",
                "source_data/zz/inner.gdt",
                "texture_assets/sub/t1.gdt",
                "texture_assets/t2.gdt",
                "xanim_export/x.gdt",
                "usermaps/map/u.gdt",
                "mods/m.gdt",
                "model_export/m.gdt",
            ]
        );
    }

    #[test]
    fn a_file_under_two_listed_folders_is_loaded_once_where_it_first_comes() {
        let (_g, root) = tmp();
        write_list(&root, "art_assets\nart_assets\\t6_legacy\ntexture_assets\n");
        touch(&root.join("art_assets/t6_legacy/old.gdt"));
        touch(&root.join("art_assets/new.gdt"));
        touch(&root.join("texture_assets/tex.gdt"));
        let found = enumerate_gdts_in(&root);
        assert_eq!(
            found.iter().map(|s| s.relative_name.as_str()).collect::<Vec<_>>(),
            ["art_assets/new.gdt", "art_assets/t6_legacy/old.gdt", "texture_assets/tex.gdt"]
        );
    }

    #[test]
    fn a_listed_folder_inside_source_data_keeps_the_source_data_position() {
        let (_g, root) = tmp();
        write_list(&root, "source_data\\blak\n");
        touch(&root.join("source_data/blak/a.gdt"));
        touch(&root.join("source_data/z.gdt"));
        assert_eq!(names(&root), ["source_data/z.gdt", "source_data/blak/a.gdt"]);
    }

    #[test]
    fn missing_folders_give_nothing_and_an_unavailable_install_gives_nothing() {
        let (_g, root) = tmp();
        assert!(enumerate_gdts_in(&root).is_empty());
        assert!(enumerate_gdts(&GameEnvironment::default()).is_empty());
        assert!(gdt_roots(&GameEnvironment::default()).is_empty());
    }

    #[test]
    fn hidden_files_are_included() {
        let (_g, root) = tmp();
        touch(&root.join("source_data/.gdt"));
        touch(&root.join("source_data/h.gdt"));
        #[cfg(windows)]
        {
            let status = std::process::Command::new("attrib")
                .args(["+h", &root.join("source_data/h.gdt").to_string_lossy()])
                .status();
            assert!(status.is_ok());
        }
        assert_eq!(names(&root), ["source_data/.gdt", "source_data/h.gdt"]);
    }
}
