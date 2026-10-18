//! The disk side of the editor's file fields (AP-PROP-16, -58, -62): whether a value names a file that exists (checked
//! in the background, trusted for 5 s), where Browse opens and what it offers, the file and bone lists the suggest
//! fields show, a model's surfaces, and what a deffile button may read (`ReadTextFile`). Every disk touch is meant to run
//! off the UI thread and is cached, so a keystroke or a row being drawn never waits on it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use ap_gdf::{PropertyDef, PropertyFileKind};


/// How long a check is trusted before the next validation checks again.
const FRESH: Duration = Duration::from_secs(5);
/// Every distinct file value a session validates is remembered; past this many the cache starts over.
const PROBE_LIMIT: usize = 20_000;

static PROBES: Mutex<Option<HashMap<String, (Instant, bool)>>> = Mutex::new(None);
static PENDING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// A raw GDT path as a file path: escaped (`\\`) and forward separators become one backslash.
pub fn unescape(raw: &str) -> String {
    raw.trim().trim_matches('"').replace("\\\\", "\\").replace('/', "\\").trim_start_matches('\\').to_owned()
}

/// A value that can be looked for on disk: it has an extension (a name the game resolves, like an fx name, is not a
/// path), no wildcards and no characters a path can't hold.
fn checkable(raw: &str) -> Option<String> {
    let value = unescape(raw);
    let ext = Path::new(&value).extension().map(|e| e.len() + 1).unwrap_or(0);
    let invalid = |c: char| matches!(c, '"' | '<' | '>' | '|') || c.is_control();
    (!value.is_empty() && ext >= 2 && !value.contains(['*', '?']) && !value.contains(invalid)).then_some(value)
}

/// One file to look for.
pub struct Request {
    key: String,
    kind: PropertyFileKind,
    install: PathBuf,
    dir: PathBuf,
    value: String,
}

/// The ⚠ line for a file field whose value names no file on disk, from what is known now (never touches the disk);
/// none when the file exists, isn't known yet, or the value isn't a file path. An unknown or stale value is queued in
/// `queue` for [`run`].
pub fn missing_problem(def: &PropertyDef, raw: &str, install: Option<&Path>, queue: &mut Vec<Request>) -> Option<String> {
    if def.file_kind == PropertyFileKind::None {
        return None;
    }
    let install = install?;
    let value = checkable(raw)?;
    let dir = root_dir(install, def);
    let key = format!("{:?}|{}|{value}", def.file_kind, dir.display()).to_lowercase();
    let known = PROBES.lock().ok().and_then(|p| p.as_ref().and_then(|m| m.get(&key).copied()));
    if known.is_none_or(|(at, _)| at.elapsed() > FRESH) && !queue.iter().any(|r| r.key == key) {
        queue.push(Request { key, kind: def.file_kind, install: install.to_path_buf(), dir, value: value.clone() });
    }
    match known {
        Some((_, false)) => {
            let shown = if Path::new(&value).is_absolute() || def.relative_root.trim().is_empty() {
                value
            } else {
                format!("{}\\{value}", root_name(def))
            };
            Some(format!("No file at ‘{shown}’"))
        }
        _ => None,
    }
}

/// Blocking: the value as given under the field's folder, then under the install (and, for images, the texture_assets
/// and model_export folders APE also looks in). A folder counts as present; an unreadable path counts as present.
fn exists(kind: PropertyFileKind, install: &Path, dir: &Path, value: &str) -> bool {
    let present = |p: PathBuf| p.try_exists().unwrap_or(true);
    if Path::new(value).is_absolute() {
        return present(PathBuf::from(value));
    }
    present(dir.join(value))
        || present(install.join(value))
        || kind == PropertyFileKind::Texture
            && (present(install.join("texture_assets").join(value)) || present(install.join("model_export").join(value)))
}

/// Checks `requests` on this thread and remembers the answers. True when any answer differs from what was known, so
/// the ⚠s should be worked out again.
pub fn run(requests: Vec<Request>) -> bool {
    let mut changed = false;
    for r in requests {
        let claimed = PENDING.lock().ok().is_some_and(|mut p| p.get_or_insert_with(HashSet::new).insert(r.key.clone()));
        if !claimed {
            continue;
        }
        let found = exists(r.kind, &r.install, &r.dir, &r.value);
        if let Ok(mut probes) = PROBES.lock() {
            let map = probes.get_or_insert_with(HashMap::new);
            changed |= map.get(&r.key).is_none_or(|(_, before)| *before != found);
            if map.len() >= PROBE_LIMIT {
                map.clear();
            }
            map.insert(r.key.clone(), (Instant::now(), found));
        }
        if let Ok(mut pending) = PENDING.lock() {
            pending.get_or_insert_with(HashSet::new).remove(&r.key);
        }
    }
    changed
}

/// Forgets every check (a new install root).
#[allow(dead_code, reason = "tests reset the cache between cases")]
pub fn reset() {
    if let Ok(mut p) = PROBES.lock() {
        *p = None;
    }
}

/// One entry of the picker's file-type list: a name ("Models") and its patterns (`*.xmodel_bin`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFilter {
    pub name: String,
    pub patterns: Vec<String>,
}

/// The folder a file field's values are relative to: the install, then the field's own folder.
pub fn root_dir(install: &Path, def: &PropertyDef) -> PathBuf {
    let relative = def.relative_root.trim().replace('/', "\\");
    let relative = relative.trim_matches('\\');
    if relative.is_empty() { install.to_path_buf() } else { install.join(relative) }
}

/// The field's folder as modders name it ("model_export"); "the BO3 folder" for none.
pub fn root_name(def: &PropertyDef) -> String {
    let relative = def.relative_root.trim().replace('/', "\\");
    let relative = relative.trim_matches('\\');
    if relative.is_empty() { "the BO3 folder".to_owned() } else { relative.to_owned() }
}

// ── Browse ──────────────────────────────────────────────────────────────────────────────────────────────────────────

/// Where the picker opens: the folder of the field's current file when it has one, else the field's folder, else the
/// install.
pub fn start_dir(install: &Path, def: &PropertyDef, raw: &str) -> PathBuf {
    let dir = root_dir(install, def);
    if !raw.trim().is_empty() {
        let value = unescape(raw);
        let full = if Path::new(&value).is_absolute() { PathBuf::from(&value) } else { dir.join(&value) };
        if let Some(parent) = full.parent().filter(|p| p.is_dir()) {
            return parent.to_path_buf();
        }
    }
    if dir.is_dir() { dir } else { install.to_path_buf() }
}

/// The picker's file types: the deffile's filter when it names one ("Collision Map Files (*.map)|*.map"), else the
/// kind's own (xmodel and xanim exports, images); always ending with all files, since APE accepts any.
pub fn file_types(def: &PropertyDef) -> Vec<FileFilter> {
    use FileFilter as FileType;
    let mut types = Vec::new();
    for part in def.file_filter.split('|').map(str::trim).filter(|p| !p.is_empty()) {
        let (Some(open), Some(close)) = (part.find('('), part.rfind(')')) else { continue };
        if close <= open {
            continue;
        }
        let globs: Vec<String> =
            part[open + 1..close].split([';', ' ', ',']).filter(|g| !g.is_empty()).map(str::to_owned).collect();
        if !globs.is_empty() && !globs.iter().all(|g| g == "*.*") && globs.iter().any(|g| g.contains('*')) {
            let name = part[..open].trim();
            types.push(FileType { name: if name.is_empty() { part.to_owned() } else { name.to_owned() }, patterns: globs });
        }
    }
    if types.is_empty() {
        let own = match def.file_kind {
            PropertyFileKind::Model => Some(("Models", &["*.xmodel_bin", "*.xmodel_export"][..])),
            PropertyFileKind::Anim => Some(("Animations", &["*.xanim_bin", "*.xanim_export"][..])),
            PropertyFileKind::Texture => Some(("Images", &["*.tif", "*.tiff", "*.png", "*.tga", "*.exr", "*.dds"][..])),
            _ => None,
        };
        if let Some((name, globs)) = own {
            types.push(FileType { name: name.to_owned(), patterns: globs.iter().map(|g| (*g).to_owned()).collect() });
        }
    }
    types.push(FileType { name: "All files".to_owned(), patterns: vec!["*".to_owned()] });
    types
}

// ── File lists (FileCombo) and models ───────────────────────────────────────────────────────────────────────────────

/// A cache of name lists, each stamped with the write time of what it was read from.
type Cache<K> = Mutex<Option<HashMap<K, (SystemTime, Vec<String>)>>>;

static LISTINGS: Cache<String> = Mutex::new(None);

fn glob_matches(name: &str, glob: &str) -> bool {
    match glob.strip_prefix('*') {
        Some(rest) => name.to_lowercase().ends_with(&rest.to_lowercase()),
        None => name.eq_ignore_ascii_case(glob),
    }
}

/// The file names a FileCombo offers: the files in its folder matching its file types (all of them when it names
/// none), sorted ignoring case; cached until the folder changes. Blocking: call off the UI thread.
pub fn list_files(install: &Path, def: &PropertyDef) -> Vec<String> {
    let dir = root_dir(install, def);
    let globs: Vec<String> = file_types(def)
        .into_iter()
        .flat_map(|t| t.patterns)
        .filter(|g| g != "*" && g != "*.*")
        .collect();
    let Ok(stamp) = std::fs::metadata(&dir).and_then(|m| m.modified()) else { return Vec::new() };
    let key = format!("{}|{}", dir.display(), globs.join(";")).to_lowercase();
    if let Some((at, files)) = LISTINGS.lock().ok().and_then(|l| l.as_ref().and_then(|m| m.get(&key).cloned()))
        && at == stamp
    {
        return files;
    }
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| globs.is_empty() || globs.iter().any(|g| glob_matches(n, g)))
                .collect()
        })
        .unwrap_or_default();
    files.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(a, b));
    if let Ok(mut listings) = LISTINGS.lock() {
        listings.get_or_insert_with(HashMap::new).insert(key, (stamp, files.clone()));
    }
    files
}

const MODEL_EXTENSIONS: [&str; 2] = ["xmodel_bin", "xmodel_export"];

/// The xmodel_bin a model value names (an export's sibling bin): under model_export, then the install.
pub fn model_file(raw: &str, install: &Path) -> Option<PathBuf> {
    let value = unescape(raw);
    let ext = Path::new(&value).extension()?.to_string_lossy().to_lowercase();
    if !MODEL_EXTENSIONS.contains(&ext.as_str()) {
        return None;
    }
    let bin = Path::new(&value).with_extension("xmodel_bin");
    let candidates: Vec<PathBuf> = if bin.is_absolute() {
        vec![bin]
    } else {
        vec![install.join("model_export").join(&bin), install.join(&bin)]
    };
    candidates.into_iter().find(|c| c.is_file())
}

static SKELETONS: Cache<PathBuf> = Mutex::new(None);
static SURFACES: Cache<PathBuf> = Mutex::new(None);

fn cached(
    cache: &Cache<PathBuf>,
    path: &Path,
    read: impl FnOnce(&Path) -> Option<Vec<String>>,
) -> Option<Vec<String>> {
    let stamp = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    if let Some((at, names)) = cache.lock().ok().and_then(|c| c.as_ref().and_then(|m| m.get(path).cloned()))
        && at == stamp
    {
        return Some(names);
    }
    let names = read(path)?;
    if let Ok(mut c) = cache.lock() {
        c.get_or_insert_with(HashMap::new).insert(path.to_path_buf(), (stamp, names.clone()));
    }
    Some(names)
}

/// The bone (tag) names of an xmodel_bin, distinct and ordinal-sorted; none when it can't be read. Cached per file
/// until it changes. Blocking: call off the UI thread.
pub fn bones_of(path: &Path) -> Option<Vec<String>> {
    cached(&SKELETONS, path, |p| Some(tidy_bones(ap_render_data::conversion::xmodel::bone_names(p).ok()?)))
}

/// Bones as a suggestion list offers them: no empty names, ordinal-sorted, each once (AP-PROP-62).
pub fn tidy_bones(mut bones: Vec<String>) -> Vec<String> {
    bones.retain(|b| !b.is_empty());
    bones.sort();
    bones.dedup();
    bones
}

/// Surface materials as a suggestion list offers them: no empty names, sorted ignoring case, each once (AP-PROP-62).
pub fn tidy_surfaces(mut names: Vec<String>) -> Vec<String> {
    names.retain(|n| !n.is_empty());
    names.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(a, b));
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

/// The material names the surfaces of an xmodel_bin use, sorted; none when it can't be read. Cached per file until it
/// changes. Blocking: call off the UI thread.
pub fn surfaces_of(path: &Path) -> Option<Vec<String>> {
    cached(&SURFACES, path, |p| {
        Some(tidy_surfaces(ap_render_data::conversion::xmodel::model_materials(p).ok()?))
    })
}


// ── What a deffile button may read and keep ─────────────────────────────────────────────────────────────────────────

/// The largest file `ReadTextFile` reads, in bytes.
const MAX_TEXT: u64 = 16 * 1024 * 1024;

/// A deffile `ReadTextFile( path )`, read-only and inside the install: relative to AssetWorks, else to the install
/// root. Anything outside reads as empty.
pub fn read_install_text(root: &Path, path: &str) -> Vec<String> {
    if path.is_empty() {
        return Vec::new();
    }
    let Ok(root) = root.canonicalize() else { return Vec::new() };
    for candidate in [root.join("AssetWorks").join(path), root.join(path)] {
        let Ok(full) = candidate.canonicalize() else { continue };
        if !full.starts_with(&root) || !full.is_file() {
            continue;
        }
        if std::fs::metadata(&full).is_ok_and(|m| m.len() > MAX_TEXT) {
            return Vec::new();
        }
        // All or nothing: a read that fails partway returns no lines rather than some of them.
        return std::fs::read_to_string(&full).map(|t| t.lines().map(str::to_owned).collect()).unwrap_or_default();
    }
    Vec::new()
}

static CLIPBOARD: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// Copy and Paste (destructibledef) use a format of the deffile's own; nothing else reads it, so it stays here.
pub fn deffile_clipboard_get(key: &str) -> String {
    CLIPBOARD.lock().ok().and_then(|c| c.as_ref().and_then(|m| m.get(key).cloned())).unwrap_or_default()
}

pub fn deffile_clipboard_set(key: &str, value: &str) {
    if let Ok(mut c) = CLIPBOARD.lock() {
        c.get_or_insert_with(HashMap::new).insert(key.to_owned(), value.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prop_62_bones_are_distinct_and_ordinal_sorted() {
        let bones = ["tag_flash", "j_gun", "", "J_Gun", "tag_clip", "j_gun"].map(String::from).to_vec();
        // Ordinal: capitals sort before lower case.
        assert_eq!(tidy_bones(bones), ["J_Gun", "j_gun", "tag_clip", "tag_flash"]);
    }

    #[test]
    fn ap_prop_62_surfaces_are_distinct_and_sorted_ignoring_case() {
        let names = ["mtl_b", "MTL_a", "", "mtl_A", "mtl_b"].map(String::from).to_vec();
        assert_eq!(tidy_surfaces(names), ["MTL_a", "mtl_b"]);
    }

    #[test]
    fn ap_prop_17_the_picker_opens_in_the_files_folder_else_the_field_root_else_the_install() {
        use ap_gdf::PropertyKind;
        let install = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut def = PropertyDef::new("path", "Path", "c", PropertyKind::Text, "");
        // Nothing set: the field's folder when it exists.
        def.relative_root = "src".into();
        assert_eq!(start_dir(install, &def, ""), install.join("src"));
        // A folder that doesn't exist falls back to the install.
        def.relative_root = "no_such_folder".into();
        assert_eq!(start_dir(install, &def, ""), install.to_path_buf());
        // The current file's folder, when that exists.
        def.relative_root = String::new();
        assert_eq!(start_dir(install, &def, r"src\field_files.rs"), install.join("src"));
        assert_eq!(start_dir(install, &def, r"no_such_folder\x.xmodel"), install.to_path_buf());
    }

    /// The probe cache and the listings are process-wide: the tests that use them take turns.
    static TURNS: Mutex<()> = Mutex::new(());

    fn turn() -> std::sync::MutexGuard<'static, ()> {
        TURNS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn probe(kind: PropertyFileKind, dir: &Path, value: &str) -> Request {
        Request {
            key: format!("{kind:?}|{}|{value}", dir.display()).to_lowercase(),
            kind,
            install: dir.to_path_buf(),
            dir: dir.to_path_buf(),
            value: value.to_owned(),
        }
    }

    fn probe_count() -> usize {
        PROBES.lock().ok().and_then(|p| p.as_ref().map(HashMap::len)).unwrap_or(0)
    }

    fn texture_def() -> PropertyDef {
        let mut def = PropertyDef::new("colorMap", "Color map", "Textures", ap_gdf::PropertyKind::Text, "");
        def.file_kind = PropertyFileKind::Texture;
        def
    }

    #[test]
    fn ap_prop_16_only_values_that_look_like_paths_are_checked() {
        assert_eq!(checkable("weapons\\\\gun.tif").as_deref(), Some("weapons\\gun.tif"));
        // A name the game resolves, wildcards and impossible characters are never flagged.
        assert_eq!(checkable("fx_muzzle_flash"), None);
        assert_eq!(checkable("a\\*.tif"), None);
        assert_eq!(checkable("a<b>.tif"), None);
        assert_eq!(checkable("  "), None);
    }

    #[test]
    fn ap_prop_16_a_missing_file_reads_no_file_at_root_value_once_known() {
        let _turn = turn();
        reset();
        let dir = std::env::temp_dir().join(format!("apex-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("model_export")).unwrap();
        std::fs::write(dir.join("model_export").join("there.tif"), b"x").unwrap();
        let mut def = texture_def();
        def.relative_root = "model_export".into();
        let mut queue = Vec::new();
        // Unknown at first: nothing said, a check queued.
        assert_eq!(missing_problem(&def, "gone.tif", Some(&dir), &mut queue), None);
        assert_eq!(queue.len(), 1);
        assert_eq!(missing_problem(&def, "there.tif", Some(&dir), &mut queue), None);
        assert!(run(queue));
        let mut again = Vec::new();
        assert_eq!(
            missing_problem(&def, "gone.tif", Some(&dir), &mut again).as_deref(),
            Some("No file at ‘model_export\\gone.tif’")
        );
        assert_eq!(missing_problem(&def, "there.tif", Some(&dir), &mut again), None);
        assert!(again.is_empty(), "fresh answers are not asked for again");
        // Images are also looked for under texture_assets.
        std::fs::create_dir_all(dir.join("texture_assets")).unwrap();
        std::fs::write(dir.join("texture_assets").join("art.tif"), b"x").unwrap();
        assert!(exists(PropertyFileKind::Texture, &dir, &dir.join("model_export"), "art.tif"));
        assert!(!exists(PropertyFileKind::Model, &dir, &dir.join("model_export"), "art.tif"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ap_prop_58_browse_offers_the_deffiles_types_then_the_kinds_own() {
        let mut def = texture_def();
        def.file_filter = "Collision Map Files (*.map)|All Files (*.*)".into();
        let types = file_types(&def);
        assert_eq!(types.len(), 2);
        assert_eq!(types[0].name, "Collision Map Files");
        assert_eq!(types[0].patterns, ["*.map"]);
        assert_eq!(types[1].name, "All files");
        def.file_filter.clear();
        let types = file_types(&def);
        assert_eq!(types[0].name, "Images");
        assert_eq!(types.last().unwrap().patterns, ["*"]);
    }

    #[test]
    fn ap_prop_62_file_lists_are_sorted_ignoring_case_and_filtered_by_type() {
        let dir = std::env::temp_dir().join(format!("apex-list-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["b.map", "A.map", "c.txt"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        let mut def = PropertyDef::new("k", "K", "C", ap_gdf::PropertyKind::Text, "");
        def.file_filter = "Maps (*.map)".into();
        assert_eq!(list_files(&dir, &def), ["A.map", "b.map"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ap_data_103_the_probe_cache_starts_over_past_20000_entries() {
        let _turn = turn();
        reset();
        let dir = Path::new("no-such-install");
        run((0..PROBE_LIMIT).map(|i| probe(PropertyFileKind::Model, dir, &format!("f{i}.xmodel_bin"))).collect());
        assert_eq!(probe_count(), PROBE_LIMIT);
        run(vec![probe(PropertyFileKind::Model, dir, "one-more.xmodel_bin")]);
        assert_eq!(probe_count(), 1, "the cache starts again once it is full");
        reset();
    }

    #[test]
    fn ap_data_103_a_changed_answer_asks_for_one_refresh_and_a_repeat_asks_for_none() {
        let _turn = turn();
        reset();
        let dir = std::env::temp_dir().join(format!("apex-coalesce-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("model_export")).unwrap();
        std::fs::remove_file(dir.join("model_export").join("late.tif")).ok();
        let mut def = texture_def();
        def.relative_root = "model_export".into();
        let folder = root_dir(&dir, &def);
        // Asked for twice in one pass, the value is queued once.
        let mut queue = Vec::new();
        assert_eq!(missing_problem(&def, "late.tif", Some(&dir), &mut queue), None);
        assert_eq!(missing_problem(&def, "late.tif", Some(&dir), &mut queue), None);
        assert_eq!(queue.len(), 1);
        assert!(run(queue), "a first answer is a change");
        assert!(!run(vec![probe(PropertyFileKind::Texture, &folder, "late.tif")]), "the same answer is no change");
        // The file arrives: the next check is a change, and the warning goes.
        std::fs::write(folder.join("late.tif"), b"x").unwrap();
        assert!(run(vec![probe(PropertyFileKind::Texture, &folder, "late.tif")]));
        let mut again = Vec::new();
        assert_eq!(missing_problem(&def, "late.tif", Some(&dir), &mut again), None);
        assert!(again.is_empty());
        std::fs::remove_dir_all(&dir).ok();
        reset();
    }

    #[test]
    fn ap_data_103_file_lists_and_bones_are_cached_per_path_until_they_change() {
        let _turn = turn();
        reset();
        let dir = std::env::temp_dir().join(format!("apex-percache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.map"), b"x").unwrap();
        let mut def = PropertyDef::new("k", "K", "C", ap_gdf::PropertyKind::Text, "");
        def.file_filter = "Maps (*.map)".into();
        assert_eq!(list_files(&dir, &def), ["a.map"]);
        // A new file changes the folder's write time, so the listing is read again. A coarse clock can give two
        // changes the same time, so the folder is changed again until its time has moved on.
        let listed_at = std::fs::metadata(&dir).and_then(|m| m.modified()).unwrap();
        std::fs::write(dir.join("b.map"), b"x").unwrap();
        for n in 0..10_000 {
            if std::fs::metadata(&dir).and_then(|m| m.modified()).unwrap() != listed_at {
                break;
            }
            std::fs::write(dir.join(format!("tick{n}.txt")), b"").unwrap();
        }
        assert_eq!(list_files(&dir, &def), ["a.map", "b.map"]);
        // A file that is not an xmodel has no bones and no surfaces, and nothing is remembered for it.
        let junk = dir.join("junk.xmodel_bin");
        std::fs::write(&junk, b"not a model").unwrap();
        assert_eq!(bones_of(&junk), None);
        assert_eq!(surfaces_of(&junk), None);
        assert_eq!(bones_of(&dir.join("missing.xmodel_bin")), None);
        std::fs::remove_dir_all(&dir).ok();
        reset();
    }
}
