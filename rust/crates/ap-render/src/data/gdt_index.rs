//! The install's GDTs as an asset lookup (C# `GdtIndex`, `LayeredGdtLookup`): `source_data` and `model_export`, with
//! `texture_assets`, `art_assets` and `xanim_export` behind them (APE resolves through gdtdb, which covers those too).
//! The editor hands in its own lookup instead, so unsaved edits preview.
//!
//! The index holds where each entry is, not what it says: a full install has 160,000 entries in these folders and a
//! preview asks for a few dozen, so parsing every field of every one (as this did, 1.3 s before the first preview
//! could start) is work nobody reads. The first use scans each file once for its entries' names and extents, by the
//! same rules `parse_gdt` reads them with; an entry's fields are parsed from its own text the first time it is asked
//! for, and kept.

use std::collections::HashMap;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::SystemTime;

use ap_gdt::encoding::GdtEncoding;
use ap_gdt::parse::fold_key;
use ap_render_data::assets::gdt::{GdtEntry, GdtLookup, parse_gdt};
use rayon::prelude::*;

/// A lookup the renderer can share with worker threads.
pub trait SharedLookup: GdtLookup + Send + Sync {}
impl<T: GdtLookup + Send + Sync> SharedLookup for T {}

/// Every `*.gdt` under some roots, scanned on first use; later files win.
/// Clones share the same snapshot; calling [`GdtIndex::invalidate`] drops the cached snapshot (and bumps the
/// generation so an in-flight scan cannot replace a newer invalidation).
#[derive(Clone)]
pub struct GdtIndex {
    inner: Arc<GdtIndexInner>,
}

struct GdtIndexInner {
    roots: Vec<PathBuf>,
    snapshot: RwLock<Option<Arc<Snapshot>>>,
    /// Single-flight guard so concurrent callers don't duplicate a full rescan.
    build: Mutex<()>,
    generation: AtomicU64,
}

/// One scanned file, as it was when scanned.
struct Scanned {
    path: PathBuf,
    length: u64,
    modified: Option<SystemTime>,
    /// All ASCII: an entry's extent in the text is its extent in the file, so its bytes can be read alone.
    ascii: bool,
}

/// One entry: its name and where its text is.
struct Slot {
    name: String,
    file: u32,
    text: Range<usize>,
}

struct Snapshot {
    files: Vec<Scanned>,
    /// Every entry, in file order.
    all: Vec<Slot>,
    /// The last entry of each (folded) name.
    last: HashMap<String, usize>,
    /// Every entry of each name, oldest first.
    by_name: HashMap<String, Vec<usize>>,
    /// The entries read so far, by their place in the index (`None`: its file no longer has it).
    read: Mutex<HashMap<usize, Option<Arc<GdtEntry>>>>,
    merged: Mutex<HashMap<usize, GdtEntry>>,
}

// ── The scan: `parse_gdt`'s walk over a file, keeping only each entry's name and extent ─────────────────────────────

/// Skips white space and `//` comments, as `parse_gdt` does (`char::is_whitespace`, a comment to the line's end).
fn skip_ws(text: &str, i: &mut usize) {
    let b = text.as_bytes();
    while *i < b.len() {
        let c = b[*i];
        if c < 0x80 {
            if matches!(c, 9..=13 | 32) {
                *i += 1;
            } else if c == b'/' && b.get(*i + 1) == Some(&b'/') {
                while *i < b.len() && b[*i] != b'\n' {
                    *i += 1;
                }
            } else {
                break;
            }
        } else {
            match text[*i..].chars().next() {
                Some(ch) if ch.is_whitespace() => *i += ch.len_utf8(),
                _ => break,
            }
        }
    }
}

/// Steps over one character (whatever it is).
fn step(text: &str, i: &mut usize) {
    *i += text.get(*i..).and_then(|rest| rest.chars().next()).map_or(1, char::len_utf8);
}

/// `parse_gdt`'s `read_string`: steps over one character (the opening quote), then runs to the next quote and past
/// it, or to the end. Returns what lies between.
fn read_string(text: &str, i: &mut usize) -> Range<usize> {
    let b = text.as_bytes();
    if *i >= b.len() {
        *i = b.len();
        return b.len()..b.len();
    }
    step(text, i);
    let start = (*i).min(b.len());
    match b[start..].iter().position(|&c| c == b'"') {
        Some(n) => {
            *i = start + n + 1;
            start..start + n
        }
        None => {
            *i = b.len();
            start..b.len()
        }
    }
}

/// Each entry of a GDT's text: its name's extent and its own (from the name's quote to the end of its body).
fn scan(text: &str) -> Vec<(Range<usize>, Range<usize>)> {
    let b = text.as_bytes();
    let n = b.len();
    let mut out = Vec::new();
    let mut i = 0usize;
    skip_ws(text, &mut i);
    if i < n && b[i] == b'{' {
        i += 1;
    }
    loop {
        skip_ws(text, &mut i);
        if i >= n || b[i] == b'}' {
            break;
        }
        if b[i] != b'"' {
            step(text, &mut i);
            continue;
        }
        let start = i;
        let name = read_string(text, &mut i);
        skip_ws(text, &mut i);
        if i < n && (b[i] == b'(' || b[i] == b'[') {
            let close = if b[i] == b'(' { b')' } else { b']' };
            i += 1;
            skip_ws(text, &mut i);
            read_string(text, &mut i);
            skip_ws(text, &mut i);
            if i < n && b[i] == close {
                i += 1;
            }
        }
        skip_ws(text, &mut i);
        if i < n && b[i] == b'{' {
            i += 1;
            loop {
                skip_ws(text, &mut i);
                if i >= n {
                    break;
                }
                if b[i] == b'}' {
                    i += 1;
                    break;
                }
                if b[i] != b'"' {
                    step(text, &mut i);
                    continue;
                }
                read_string(text, &mut i);
                skip_ws(text, &mut i);
                if i < n && b[i] == b'"' {
                    read_string(text, &mut i);
                }
            }
        }
        out.push((name, start..i.min(n)));
    }
    out
}

/// A file as scanned, with its entries' names and extents.
type ScannedFile = (Scanned, Vec<(String, Range<usize>)>);

/// Scans one file; `None` when it can't be read.
fn scan_file(path: &Path) -> Option<ScannedFile> {
    // A file that can't be read (one mid-save) is skipped, as the C# skipped an IOException.
    let mut file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.read_to_end(&mut bytes).ok()?;
    let ascii = bytes.is_ascii();
    let text = GdtEncoding::western().decode(&bytes);
    let entries = scan(&text).into_iter().map(|(name, extent)| (text[name].to_owned(), extent)).collect();
    Some((Scanned { path: path.to_path_buf(), length: meta.len(), modified: meta.modified().ok(), ascii }, entries))
}

impl GdtIndex {
    pub fn new(roots: Vec<PathBuf>) -> GdtIndex {
        GdtIndex {
            inner: Arc::new(GdtIndexInner {
                roots,
                snapshot: RwLock::new(None),
                build: Mutex::new(()),
                generation: AtomicU64::new(0),
            }),
        }
    }

    /// `source_data` and `model_export`.
    pub fn for_install(root: &Path) -> GdtIndex {
        GdtIndex::new(vec![root.join("source_data"), root.join("model_export")])
    }

    /// `texture_assets`, `art_assets`, `xanim_export`.
    pub fn for_install_extras(root: &Path) -> GdtIndex {
        GdtIndex::new(vec![root.join("texture_assets"), root.join("art_assets"), root.join("xanim_export")])
    }

    /// Drops the current index snapshot so the next lookup or [`GdtIndex::warm`] rescans disk.
    /// Does no I/O on the calling thread.
    pub fn invalidate(&self) {
        self.inner.generation.fetch_add(1, Ordering::AcqRel);
        *self.inner.snapshot.write().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Scans the GDTs now (they are otherwise scanned at the first lookup): a background task warms the index so the
    /// first preview doesn't wait for it.
    pub fn warm(&self) {
        let _ = self.snapshot();
    }

    /// [`GdtIndex::warm`] on at most `threads` threads of its own, leaving the other cores to whatever else is
    /// starting (a launch scans while the window is still being made).
    pub fn warm_on(&self, threads: usize) {
        match rayon::ThreadPoolBuilder::new().num_threads(threads.max(1)).build() {
            Ok(pool) => pool.install(|| self.warm()),
            Err(_) => self.warm(),
        }
    }

    fn snapshot(&self) -> Arc<Snapshot> {
        if let Some(s) = self.inner.snapshot.read().unwrap_or_else(PoisonError::into_inner).as_ref() {
            return Arc::clone(s);
        }
        let _build = self.inner.build.lock().unwrap_or_else(PoisonError::into_inner);
        // Loop in case invalidate() ran while we were building: never publish a snapshot from an older generation.
        loop {
            if let Some(s) = self.inner.snapshot.read().unwrap_or_else(PoisonError::into_inner).as_ref() {
                return Arc::clone(s);
            }
            let epoch = self.inner.generation.load(Ordering::Acquire);
            let built = Arc::new(self.build_snapshot());
            let mut slot = self.inner.snapshot.write().unwrap_or_else(PoisonError::into_inner);
            if self.inner.generation.load(Ordering::Acquire) == epoch {
                *slot = Some(Arc::clone(&built));
                return built;
            }
        }
    }

    fn build_snapshot(&self) -> Snapshot {
        let mut files: Vec<PathBuf> = Vec::new();
        for root in &self.inner.roots {
            let mut found = Vec::new();
            collect(root, &mut found);
            found.sort_by_key(|p| p.to_string_lossy().to_lowercase());
            files.extend(found);
        }
        let scanned: Vec<Option<ScannedFile>> = files.par_iter().map(|f| scan_file(f)).collect();
        let total = scanned.iter().flatten().map(|(_, e)| e.len()).sum();
        let mut snapshot = Snapshot {
            files: Vec::with_capacity(scanned.len()),
            all: Vec::with_capacity(total),
            last: HashMap::with_capacity(total),
            by_name: HashMap::with_capacity(total),
            read: Mutex::new(HashMap::new()),
            merged: Mutex::new(HashMap::new()),
        };
        for (file, entries) in scanned.into_iter().flatten() {
            let at = snapshot.files.len() as u32;
            snapshot.files.push(file);
            for (name, text) in entries {
                let key = fold_key(&name).into_owned();
                let i = snapshot.all.len();
                snapshot.last.insert(key.clone(), i);
                snapshot.by_name.entry(key).or_default().push(i);
                snapshot.all.push(Slot { name, file: at, text });
            }
        }
        snapshot
    }
}

impl Snapshot {
    /// The entry at `i` as its file has it, read the first time it is asked for.
    fn own(&self, i: usize) -> Option<Arc<GdtEntry>> {
        if let Some(known) = self.read.lock().unwrap_or_else(PoisonError::into_inner).get(&i) {
            return known.clone();
        }
        let slot = &self.all[i];
        let entry = read_entry(&self.files[slot.file as usize], slot).map(Arc::new);
        self.read.lock().unwrap_or_else(PoisonError::into_inner).entry(i).or_insert(entry).clone()
    }

    /// The entry at `i` with its parent chain merged (root first, children overriding; the first gdf wins).
    fn merged(&self, i: usize) -> Option<GdtEntry> {
        let e = self.own(i)?;
        if e.parent.is_none() {
            return Some((*e).clone());
        }
        if let Some(m) = self.merged.lock().unwrap_or_else(PoisonError::into_inner).get(&i) {
            return Some(m.clone());
        }
        let mut chain: Vec<Arc<GdtEntry>> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut cur = Some(i);
        while let Some(c) = cur {
            // An entry whose file no longer has it ends the chain there.
            let Some(entry) = self.own(c) else { break };
            if !seen.insert(fold_key(&entry.name).into_owned()) {
                break;
            }
            cur = entry.parent.as_ref().and_then(|p| self.last.get(fold_key(p).as_ref()).copied());
            chain.push(entry);
        }
        let mut fields = HashMap::new();
        let mut gdf = None;
        for entry in chain.iter().rev() {
            if gdf.is_none() {
                gdf = entry.gdf.clone();
            }
            for (k, v) in &entry.fields {
                fields.insert(k.clone(), v.clone());
            }
        }
        let m = GdtEntry { gdf, fields, ..(*e).clone() };
        self.merged.lock().unwrap_or_else(PoisonError::into_inner).insert(i, m.clone());
        Some(m)
    }
}

/// Reads one entry from its file. A file that is as it was when scanned gives up the entry's own text (read alone
/// when the file is ASCII); one that changed since is read whole and the entry is the last of its name in it now.
fn read_entry(file: &Scanned, slot: &Slot) -> Option<GdtEntry> {
    let source = file.path.to_string_lossy();
    let mut handle = std::fs::File::open(&file.path).ok()?;
    let meta = handle.metadata().ok()?;
    let unchanged = meta.len() == file.length && meta.modified().ok() == file.modified;
    if unchanged && file.ascii {
        let mut bytes = vec![0u8; slot.text.len()];
        handle.seek(SeekFrom::Start(slot.text.start as u64)).ok()?;
        handle.read_exact(&mut bytes).ok()?;
        // Not ASCII after all: the file changed under an unchanged time; fall through to the whole file.
        if let Ok(text) = std::str::from_utf8(&bytes)
            && bytes.is_ascii()
        {
            return parse_gdt(text, &source).into_iter().next();
        }
        handle.seek(SeekFrom::Start(0)).ok()?;
    }
    let mut bytes = Vec::new();
    handle.read_to_end(&mut bytes).ok()?;
    let text = GdtEncoding::western().decode(&bytes);
    if unchanged && !file.ascii {
        return parse_gdt(text.get(slot.text.clone())?, &source).into_iter().next();
    }
    let key = fold_key(&slot.name);
    parse_gdt(&text, &source).into_iter().rev().find(|e| fold_key(&e.name) == key)
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => collect(&path, out),
            Ok(_) if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gdt")) => out.push(path),
            _ => {}
        }
    }
}

impl GdtLookup for GdtIndex {
    fn find(&self, name: &str) -> Option<GdtEntry> {
        let snapshot = self.snapshot();
        let i = *snapshot.last.get(fold_key(name).as_ref())?;
        snapshot.merged(i)
    }

    /// Newest to oldest, the first whose merged type matches (or has none).
    fn find_typed(&self, name: &str, type_: &str) -> Option<GdtEntry> {
        let snapshot = self.snapshot();
        let list = snapshot.by_name.get(fold_key(name).as_ref())?;
        list.iter()
            .rev()
            .filter_map(|&i| snapshot.merged(i))
            .find(|m| m.gdf.as_deref().is_none_or(|g| GdtEntry::is_type(g, type_)))
    }
}

/// A primary lookup with fallbacks behind it, asked in order.
pub struct LayeredLookup {
    pub layers: Vec<Box<dyn SharedLookup>>,
}

impl GdtLookup for LayeredLookup {
    fn find(&self, name: &str) -> Option<GdtEntry> {
        self.layers.iter().find_map(|l| l.find(name))
    }

    fn find_typed(&self, name: &str, type_: &str) -> Option<GdtEntry> {
        self.layers.iter().find_map(|l| l.find_typed(name, type_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::path::Path;

    /// A GDT file holding these entries, in the file's own layout.
    fn gdt(entries: &str) -> String {
        format!("{{\r\n{entries}\r\n}}\r\n")
    }

    fn put(root: &Path, rel: &str, text: &str) -> PathBuf {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        p
    }

    fn field(entry: Option<GdtEntry>, key: &str) -> Option<String> {
        entry.and_then(|e| e.fields.get(key).cloned())
    }

    #[test]
    fn ap_data_13_the_roots_are_walked_for_gdts_and_only_gdts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, "source_data\\sub\\a.gdt", &gdt("\"one\" ( \"t.gdf\" ) { \"k\" \"1\" }"));
        put(root, "model_export\\B.GDT", &gdt("\"two\" ( \"t.gdf\" ) { \"k\" \"2\" }"));
        put(root, "model_export\\notes.txt", &gdt("\"ignored\" ( \"t.gdf\" ) { }"));
        put(root, "texture_assets\\c.gdt", &gdt("\"three\" ( \"t.gdf\" ) { \"k\" \"3\" }"));
        put(root, "art_assets\\d.gdt", &gdt("\"four\" ( \"t.gdf\" ) { \"k\" \"4\" }"));
        let main = GdtIndex::for_install(root);
        assert_eq!(field(main.find("one"), "k").as_deref(), Some("1"), "source_data, in subfolders");
        assert_eq!(field(main.find("two"), "k").as_deref(), Some("2"), "model_export, with an upper-case extension");
        assert!(main.find("three").is_none() && main.find("ignored").is_none());
        let extras = GdtIndex::for_install_extras(root);
        assert_eq!(field(extras.find("three"), "k").as_deref(), Some("3"));
        assert_eq!(field(extras.find("four"), "k").as_deref(), Some("4"));
        assert!(extras.find("one").is_none());
    }

    #[test]
    fn ap_data_13_files_sort_ignoring_case_and_find_takes_the_last_definition() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("source_data");
        // Ignoring case, a.gdt sorts before B.gdt, so B's definition is the last one.
        put(&root, "a.gdt", &gdt("\"dup\" ( \"t.gdf\" ) { \"k\" \"from a\" }"));
        put(&root, "B.gdt", &gdt("\"dup\" ( \"t.gdf\" ) { \"k\" \"from B\" }"));
        let index = GdtIndex::new(vec![root]);
        assert_eq!(field(index.find("dup"), "k").as_deref(), Some("from B"));
        assert_eq!(field(index.find("DUP"), "k").as_deref(), Some("from B"), "names match ignoring case");
    }

    #[test]
    fn ap_data_13_find_typed_takes_the_newest_definition_of_the_type() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("texture_assets");
        put(&root, "a.gdt", &gdt("\"thing\" ( \"image.gdf\" ) { \"k\" \"old image\" }"));
        put(&root, "b.gdt", &gdt("\"thing\" ( \"material.gdf\" ) { \"k\" \"material\" }"));
        put(&root, "c.gdt", &gdt("\"thing\" ( \"image.gdf\" ) { \"k\" \"newest image\" }"));
        let index = GdtIndex::new(vec![root]);
        assert_eq!(field(index.find_typed("thing", "image"), "k").as_deref(), Some("newest image"));
        assert_eq!(field(index.find_typed("thing", "material"), "k").as_deref(), Some("material"));
        assert!(index.find_typed("thing", "xmodel").is_none());
    }

    #[test]
    fn ap_data_13_a_file_that_cannot_be_read_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("source_data");
        put(&root, "a.gdt", &gdt("\"readable\" ( \"t.gdf\" ) { \"k\" \"1\" }"));
        let locked = put(&root, "b.gdt", &gdt("\"locked\" ( \"t.gdf\" ) { \"k\" \"2\" }"));
        // Another program holds it with no sharing at all (a save in progress), so the read fails.
        let _held = OpenOptions::new().read(true).share_mode(0).open(&locked).unwrap();
        let index = GdtIndex::new(vec![root]);
        assert_eq!(field(index.find("readable"), "k").as_deref(), Some("1"));
        assert!(index.find("locked").is_none(), "the unreadable file is skipped, not an error");
    }

    #[test]
    fn ap_data_14_a_derived_entry_merges_its_parent_chain_with_children_overriding() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("source_data");
        put(
            &root,
            "chain.gdt",
            &gdt("\"base\" ( \"t.gdf\" ) { \"a\" \"1\" \"b\" \"2\" }\r\n\"mid\" [ \"base\" ] { \"b\" \"3\" }\r\n\"child\" [ \"mid\" ] { \"c\" \"4\" }"),
        );
        let index = GdtIndex::new(vec![root]);
        let child = index.find("child").expect("child");
        assert_eq!(child.gdf.as_deref(), Some("t.gdf"), "the first type in the chain, from the root");
        assert_eq!(child.fields.get("a").map(String::as_str), Some("1"), "inherited from the root");
        assert_eq!(child.fields.get("b").map(String::as_str), Some("3"), "the middle entry overrides the root");
        assert_eq!(child.fields.get("c").map(String::as_str), Some("4"), "the child's own value");
        // The type comes from the root, and find_typed sees it.
        assert_eq!(field(index.find_typed("child", "t"), "a").as_deref(), Some("1"));
        // A parent cycle is cut, not followed forever.
        put(&dir.path().join("cycle"), "c.gdt", &gdt("\"x\" [ \"y\" ] { \"p\" \"1\" }\r\n\"y\" [ \"x\" ] { \"q\" \"2\" }"));
        let cyclic = GdtIndex::new(vec![dir.path().join("cycle")]);
        assert_eq!(field(cyclic.find("x"), "p").as_deref(), Some("1"));
    }

    /// The index as it was: every entry of every file parsed up front, later files winning, chains merged through
    /// the last entry of each name. What the lazy index must answer like.
    struct Eager {
        all: Vec<GdtEntry>,
        last: HashMap<String, usize>,
        by_name: HashMap<String, Vec<usize>>,
    }

    impl Eager {
        fn new(roots: &[PathBuf]) -> Eager {
            let mut files: Vec<PathBuf> = Vec::new();
            for root in roots {
                let mut found = Vec::new();
                collect(root, &mut found);
                found.sort_by_key(|p| p.to_string_lossy().to_lowercase());
                files.extend(found);
            }
            let parsed: Vec<Vec<GdtEntry>> = files
                .par_iter()
                .map(|f| match fs::read(f) {
                    Ok(bytes) => parse_gdt(&GdtEncoding::western().decode(&bytes), &f.to_string_lossy()),
                    Err(_) => Vec::new(),
                })
                .collect();
            let mut e = Eager { all: Vec::new(), last: HashMap::new(), by_name: HashMap::new() };
            for entry in parsed.into_iter().flatten() {
                let key = fold_key(&entry.name).into_owned();
                e.last.insert(key.clone(), e.all.len());
                e.by_name.entry(key).or_default().push(e.all.len());
                e.all.push(entry);
            }
            e
        }

        fn merged(&self, i: usize) -> GdtEntry {
            let e = &self.all[i];
            if e.parent.is_none() {
                return e.clone();
            }
            let (mut chain, mut seen, mut cur) = (Vec::new(), std::collections::HashSet::new(), Some(i));
            while let Some(c) = cur {
                let entry = &self.all[c];
                if !seen.insert(fold_key(&entry.name).into_owned()) {
                    break;
                }
                chain.push(c);
                cur = entry.parent.as_ref().and_then(|p| self.last.get(fold_key(p).as_ref()).copied());
            }
            let (mut fields, mut gdf) = (HashMap::new(), None);
            for &c in chain.iter().rev() {
                if gdf.is_none() {
                    gdf = self.all[c].gdf.clone();
                }
                fields.extend(self.all[c].fields.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
            GdtEntry { gdf, fields, ..e.clone() }
        }

        fn find(&self, name: &str) -> Option<GdtEntry> {
            self.last.get(fold_key(name).as_ref()).map(|&i| self.merged(i))
        }

        fn find_typed(&self, name: &str, type_: &str) -> Option<GdtEntry> {
            let list = self.by_name.get(fold_key(name).as_ref())?;
            list.iter().rev().map(|&i| self.merged(i)).find(|m| m.gdf.as_deref().is_none_or(|g| GdtEntry::is_type(g, type_)))
        }
    }

    /// Every entry of `roots`, asked by name and by name and type, answers as the eager index answers.
    fn assert_same_as_eager(roots: Vec<PathBuf>) -> usize {
        let eager = Eager::new(&roots);
        let lazy = GdtIndex::new(roots);
        let index = lazy.snapshot();
        assert_eq!(index.all.len(), eager.all.len(), "the scan finds the entries the parser finds");
        for (slot, entry) in index.all.iter().zip(&eager.all) {
            assert_eq!(slot.name, entry.name);
        }
        let mismatches: Vec<String> = (0..eager.all.len())
            .into_par_iter()
            .filter_map(|i| {
                let name = &eager.all[i].name;
                let own = index.own(i);
                if own.as_deref() != Some(&eager.all[i]) {
                    return Some(format!("{name}: its own entry in {}", eager.all[i].source_file));
                }
                if lazy.find(name) != eager.find(name) {
                    return Some(format!("{name}: find"));
                }
                let merged = eager.merged(i);
                let type_ = merged.gdf.as_deref().map_or("", |g| g.trim_end_matches(".gdf"));
                for t in [type_, "material", "xmodel", "image"] {
                    if lazy.find_typed(name, t) != eager.find_typed(name, t) {
                        return Some(format!("{name}: find_typed {t}"));
                    }
                }
                None
            })
            .collect();
        assert!(mismatches.is_empty(), "{} differ, first: {:?}", mismatches.len(), &mismatches[..mismatches.len().min(5)]);
        eager.all.len()
    }

    #[test]
    fn the_scan_splits_awkward_text_where_the_parser_does() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("source_data");
        let cases: &[(&str, &[u8])] = &[
            ("plain.gdt", b"{\r\n\t\"a\" ( \"t.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\"\r\n\t}\r\n\t\"b\" [ \"a\" ]\r\n\t{\r\n\t\t\"k\" \"2\"\r\n\t}\r\n}\r\n"),
            ("no_outer_brace.gdt", b"\"a\" ( \"t.gdf\" ) { \"k\" \"1\" }"),
            ("comments.gdt", b"// lead {\r\n{ // \"not\" ( \"x\" )\r\n\"a\" ( \"t.gdf\" ) // c\r\n{ // } \"\r\n\"k\" \"1\" // \"j\" \"9\"\r\n} }"),
            ("braces_in_values.gdt", b"{ \"a\" ( \"t.gdf\" ) { \"k\" \"}}{\" \"j\" \"1\" } \"b\" ( \"t.gdf\" ) { } }"),
            ("nested_braces.gdt", b"{ \"a\" ( \"t.gdf\" ) { \"k\" { x } \"j\" \"1\" } \"b\" ( \"t.gdf\" ) { \"k\" \"2\" } }"),
            ("key_without_value.gdt", b"{ \"a\" ( \"t.gdf\" ) { \"k\" \"j\" \"1\" \"last\" } \"b\" ( \"t.gdf\" ) { \"k\" } }"),
            ("no_brackets.gdt", b"{ \"junk\" \"b\" ( \"t.gdf\" ) { \"k\" \"1\" } \"c\" { \"k\" \"2\" } }"),
            ("empty_brackets.gdt", b"{ \"a\" ( ) { \"k\" \"1\" } \"b\" [ ] { } \"c\" ( \"t.gdf\" { \"k\" \"3\" } }"),
            ("stray.gdt", b"{ ??? \"a\" ( \"t.gdf\" ) { ; \"k\" \"1\" x } ; \"b\" [ \"a\" ] { } }"),
            ("unclosed_body.gdt", b"{ \"a\" ( \"t.gdf\" ) { \"k\" \"1\""),
            ("unclosed_string.gdt", b"{ \"a\" ( \"t.gdf\" ) { \"k\" \"1"),
            ("unclosed_name.gdt", b"{ \"a\" ( \"t.gdf\" ) { } \"b"),
            ("ends_in_header.gdt", b"{ \"a\" ( \"t.gdf\" ) { } \"b\" ("),
            ("ends_after_bracket.gdt", b"{ \"a\" ( \"t.gdf\""),
            ("empty.gdt", b""),
            ("stub.gdt", b"{\r\n}\r\n"),
            ("after_the_close.gdt", b"{ \"a\" ( \"t.gdf\" ) { } } \"b\" ( \"t.gdf\" ) { }"),
            ("duplicates.gdt", b"{ \"a\" ( \"t.gdf\" ) { \"k\" \"1\" } \"A\" ( \"u.gdf\" ) { \"k\" \"2\" } \"a\" [ \"A\" ] { \"j\" \"3\" } }"),
            // Windows-1252: an accented name and value, a no-break space between tokens (white space to the parser).
            ("western.gdt", b"{ \"caf\xE9\" ( \"t.gdf\" )\xA0{ \"k\" \"na\xEFve\" \xA0 \"j\" \"1\" } \xE9 \"b\" ( \"t.gdf\" ) { \"k\" \"\x80\" } }"),
            ("western_bracket.gdt", b"{ \"a\" (\xE9\"t.gdf\" ) { \"k\" \"1\" } \"b\" [\xA0\"a\" ] { } }"),
        ];
        for (name, bytes) in cases {
            put_bytes(&root, name, bytes);
        }
        let n = assert_same_as_eager(vec![root]);
        assert!(n > 30, "the cases hold entries ({n})");
    }

    fn put_bytes(root: &Path, rel: &str, bytes: &[u8]) -> PathBuf {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn an_entry_is_read_when_asked_for_and_a_file_changed_since_the_scan_reads_as_it_is_now() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("source_data");
        let a = put(&root, "a.gdt", &gdt("\"one\" ( \"t.gdf\" ) { \"k\" \"1\" }\r\n\"two\" ( \"t.gdf\" ) { \"k\" \"2\" }"));
        let index = GdtIndex::new(vec![root]);
        index.warm();
        assert!(index.snapshot().read.lock().unwrap().is_empty(), "the scan reads no entry");
        assert_eq!(field(index.find("two"), "k").as_deref(), Some("2"));
        assert_eq!(index.snapshot().read.lock().unwrap().len(), 1, "only the entry asked for");
        // The file is rewritten (longer, so its entries moved) before `one` is first read.
        fs::write(&a, gdt("\"zero\" ( \"t.gdf\" ) { \"k\" \"0\" }\r\n\"one\" ( \"t.gdf\" ) { \"k\" \"changed\" }")).unwrap();
        assert_eq!(field(index.find("one"), "k").as_deref(), Some("changed"), "read from the file as it is now");
        assert_eq!(field(index.find("two"), "k").as_deref(), Some("2"), "what was read is kept");
        // An entry the file no longer has is not found; a file that is gone gives nothing.
        fs::write(&a, gdt("\"zero\" ( \"t.gdf\" ) { }")).unwrap();
        let fresh = GdtIndex::new(vec![dir.path().join("source_data")]);
        fresh.warm();
        fs::remove_file(&a).unwrap();
        assert!(fresh.find("zero").is_none());
    }

    /// The whole install, read only: every entry answers as the index that parsed everything up front answered.
    /// Skipped unless `APEX_TEST_BO3` names the Black Ops III folder.
    #[test]
    fn every_install_entry_answers_as_the_eager_index_did() {
        let Ok(root) = std::env::var("APEX_TEST_BO3") else { return };
        let root = Path::new(&root);
        let main = assert_same_as_eager(vec![root.join("source_data"), root.join("model_export")]);
        let extras = assert_same_as_eager(vec![root.join("texture_assets"), root.join("art_assets"), root.join("xanim_export")]);
        assert!(main > 1000, "the install's entries were read ({main}, {extras})");
    }

    #[test]
    fn ap_data_14_the_layered_lookup_asks_its_layers_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let primary = dir.path().join("primary");
        let fallback = dir.path().join("fallback");
        put(&primary, "p.gdt", &gdt("\"dup\" ( \"material.gdf\" ) { \"k\" \"primary\" }"));
        put(&fallback, "f.gdt", &gdt("\"dup\" ( \"image.gdf\" ) { \"k\" \"fallback\" }\r\n\"only\" ( \"image.gdf\" ) { \"k\" \"only\" }"));
        let layered = LayeredLookup {
            layers: vec![Box::new(GdtIndex::new(vec![primary])), Box::new(GdtIndex::new(vec![fallback]))],
        };
        assert_eq!(field(layered.find("dup"), "k").as_deref(), Some("primary"));
        assert_eq!(field(layered.find("only"), "k").as_deref(), Some("only"));
        // A type the primary does not have falls through to the fallback.
        assert_eq!(field(layered.find_typed("dup", "image"), "k").as_deref(), Some("fallback"));
        assert_eq!(field(layered.find_typed("dup", "material"), "k").as_deref(), Some("primary"));
        assert!(layered.find("nothing").is_none());
    }

    #[test]
    fn invalidate_rescans_added_modified_and_deleted_gdts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("source_data");
        let a = put(&root, "a.gdt", &gdt("\"base\" ( \"image.gdf\" ) { \"baseImage\" \"old.tif\" }"));
        let index = GdtIndex::new(vec![root.clone()]);
        assert_eq!(field(index.find_typed("base", "image"), "baseImage").as_deref(), Some("old.tif"));
        assert!(index.find_typed("added", "image").is_none());

        // New entry appended to an existing GDT, plus a brand-new GDT file overriding `base` and adding `extra`.
        fs::write(&a, gdt("\"base\" ( \"image.gdf\" ) { \"baseImage\" \"old.tif\" }\r\n\"added\" ( \"image.gdf\" ) { \"baseImage\" \"new.tif\" }")).unwrap();
        let b = put(&root, "b.gdt", &gdt("\"base\" ( \"image.gdf\" ) { \"baseImage\" \"override.tif\" }\r\n\"child\" [ \"added\" ] { \"semantic\" \"colorMap\" }"));
        // Still stale until invalidated.
        assert!(index.find_typed("added", "image").is_none());
        assert_eq!(field(index.find_typed("base", "image"), "baseImage").as_deref(), Some("old.tif"));

        index.invalidate();
        assert_eq!(field(index.find_typed("added", "image"), "baseImage").as_deref(), Some("new.tif"));
        assert_eq!(field(index.find_typed("base", "image"), "baseImage").as_deref(), Some("override.tif"));
        assert_eq!(field(index.find_typed("child", "image"), "baseImage").as_deref(), Some("new.tif"));

        // Deleting b.gdt falls back to a.gdt after invalidate.
        fs::remove_file(&b).unwrap();
        index.invalidate();
        assert_eq!(field(index.find_typed("base", "image"), "baseImage").as_deref(), Some("old.tif"));
        assert!(index.find("child").is_none());
    }
}
