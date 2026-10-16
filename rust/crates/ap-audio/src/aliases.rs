//! The sound alias CSVs (`share/raw/sound/aliases`), indexed by name only (C# `SoundAliasIndex`, AP-SND-05, AP-SND-06):
//! each name maps to the byte offsets of its rows in the first file that defines it, so the ~17 MB of CSVs is never
//! held in memory. Rows are read back on demand ([`SoundAliasIndex::resolve`]) for the few aliases an anim uses.
//! Top-level CSVs are indexed before subfolders, so a copy in a backup folder never shadows the live one. Built once,
//! lazily (the caller runs it off the UI thread); rebuilt when a CSV is added, removed or changed (checked at most once
//! per freshness interval, before a lookup).
//!
//! 0.4.4 kept the shared index in a static per install; here the caller owns the index and shares it by `Arc`.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead as _, BufReader, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use crate::marker::{SoundState, SoundVariant};

/// How often a lookup may re-stat the folder.
pub const FRESHNESS_INTERVAL: Duration = Duration::from_secs(1);

/// What an alias name resolves to: its state and, when playable, the variants with a raw file.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundResolution {
    /// Playable, UnknownAlias, NoRawFile or Undecodable.
    pub state: SoundState,
    /// The rows with a raw file.
    pub variants: Vec<SoundVariant>,
}

impl SoundResolution {
    fn without_files(state: SoundState) -> Self {
        Self { state, variants: Vec::new() }
    }
}

#[derive(Clone, Copy)]
struct Columns {
    file_spec: Option<usize>,
    vol_min: Option<usize>,
    vol_max: Option<usize>,
}

struct IndexedFile {
    path: PathBuf,
    columns: Columns,
}

type Stamp = (u64, SystemTime);

/// One build. Never changed once built; a rebuild swaps in a new one.
#[derive(Default)]
struct Snapshot {
    /// Lower-cased name -> head of its row chain in `rows`.
    names: HashMap<String, usize>,
    /// (file, byte offset of the line, next row of the same name).
    rows: Vec<(usize, u64, Option<usize>)>,
    files: Vec<IndexedFile>,
    /// Every CSV seen and read (indexed or not), with its length and write time: a change to any is a rebuild.
    seen: HashMap<String, Stamp>,
}

/// What a build cost, for the report line.
#[derive(Clone, Copy, Debug, Default)]
pub struct IndexStats {
    /// Time the last build took.
    pub elapsed: Duration,
    /// Alias names indexed.
    pub names: usize,
    /// Rows indexed.
    pub rows: usize,
    /// CSVs indexed.
    pub files: usize,
}

#[derive(Default)]
struct Inner {
    snapshot: Option<Arc<Snapshot>>,
    since_check: Option<Instant>,
    builds: usize,
    stats: IndexStats,
}

/// The index of one install's alias CSVs.
pub struct SoundAliasIndex {
    aliases_dir: PathBuf,
    sound_assets_dir: PathBuf,
    freshness: Duration,
    inner: Mutex<Inner>,
    rebuild_gate: Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SoundAliasIndex {
    /// An index over `aliases_dir` whose rows point into `sound_assets_dir`.
    #[must_use]
    pub fn new(aliases_dir: impl Into<PathBuf>, sound_assets_dir: impl Into<PathBuf>) -> Self {
        Self {
            aliases_dir: aliases_dir.into(),
            sound_assets_dir: sound_assets_dir.into(),
            freshness: FRESHNESS_INTERVAL,
            inner: Mutex::new(Inner::default()),
            rebuild_gate: Mutex::new(()),
        }
    }

    /// The index of an install: `share/raw/sound/aliases` and `sound_assets` under its root.
    #[must_use]
    pub fn for_install(bo3_root: &Path) -> Self {
        Self::new(bo3_root.join("share").join("raw").join("sound").join("aliases"), bo3_root.join("sound_assets"))
    }

    /// Re-stat the folder at most this often (tests set it to zero).
    #[must_use]
    pub fn with_freshness(mut self, freshness: Duration) -> Self {
        self.freshness = freshness;
        self
    }

    /// How many times the index has been built (a changed CSV rebuilds it).
    #[must_use]
    pub fn builds(&self) -> usize {
        lock(&self.inner).builds
    }

    /// The last build's numbers.
    #[must_use]
    pub fn stats(&self) -> IndexStats {
        lock(&self.inner).stats
    }

    /// Builds the index if it isn't built yet. Blocking: run it on a worker.
    pub fn ready(&self) {
        if lock(&self.inner).snapshot.is_none() {
            let _gate = lock(&self.rebuild_gate);
            if lock(&self.inner).snapshot.is_none() {
                self.build();
            }
        }
    }

    fn build(&self) -> Arc<Snapshot> {
        let clock = Instant::now();
        let mut snapshot = Snapshot::default();
        for path in self.csv_files() {
            index_file(&mut snapshot, &path);
        }
        let snapshot = Arc::new(snapshot);
        let mut inner = lock(&self.inner);
        inner.snapshot = Some(Arc::clone(&snapshot));
        inner.since_check = Some(Instant::now());
        inner.builds += 1;
        inner.stats = IndexStats {
            elapsed: clock.elapsed(),
            names: snapshot.names.len(),
            rows: snapshot.rows.len(),
            files: snapshot.files.len(),
        };
        snapshot
    }

    /// The CSVs in index order: top level first, then each subfolder; an unreadable folder is skipped.
    fn csv_files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.aliases_dir) else { return files };
        let mut top = Vec::new();
        let mut dirs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => dirs.push(path),
                Ok(t) if t.is_file() && is_csv(&path) => top.push(path),
                _ => {}
            }
        }
        sort_ordinal_ignore_case(&mut top);
        sort_ordinal_ignore_case(&mut dirs);
        files.extend(top);
        for dir in dirs {
            let mut below = Vec::new();
            collect_csvs(&dir, &mut below);
            sort_ordinal_ignore_case(&mut below);
            files.extend(below);
        }
        files
    }

    /// The snapshot to resolve against: rebuilt first when a CSV was added, removed or rewritten since it was built
    /// (checked at most once per freshness interval, so a burst of lookups stats the folder once).
    fn current(&self) -> Arc<Snapshot> {
        self.ready();
        let snapshot = {
            let mut inner = lock(&self.inner);
            let Some(snapshot) = inner.snapshot.clone() else { return Arc::default() };
            if inner.since_check.is_some_and(|t| t.elapsed() < self.freshness) {
                return snapshot;
            }
            inner.since_check = Some(Instant::now());
            snapshot
        };
        let files = self.csv_files();
        let changed = files.len() != snapshot.seen.len()
            || files.iter().any(|f| match (snapshot.seen.get(&path_key(f)), stamp(f)) {
                (Some(seen), Some(now)) => *seen != now,
                _ => true,
            });
        if changed { self.rebuilt(&snapshot) } else { snapshot }
    }

    /// A snapshot newer than `stale`: built here, or by another lookup that got there first (one rebuild at a time;
    /// the others wait for it rather than each building their own).
    fn rebuilt(&self, stale: &Arc<Snapshot>) -> Arc<Snapshot> {
        let _gate = lock(&self.rebuild_gate);
        if let Some(now) = lock(&self.inner).snapshot.clone()
            && !Arc::ptr_eq(&now, stale)
        {
            return now;
        }
        self.build()
    }

    /// Every row of `alias` with a raw file under sound_assets (blocking file reads: call off the UI thread).
    #[must_use]
    pub fn resolve(&self, alias: &str) -> SoundResolution {
        self.resolve_in(alias.trim(), &self.current(), true)
    }

    fn resolve_in(&self, alias: &str, snapshot: &Arc<Snapshot>, retry: bool) -> SoundResolution {
        let Some(&head) = snapshot.names.get(&alias.to_lowercase()) else {
            return SoundResolution::without_files(SoundState::UnknownAlias);
        };
        let mut variants = Vec::new();
        let mut undecodable = 0;
        let file = &snapshot.files[snapshot.rows[head].0];
        if let Ok(stream) = File::open(&file.path) {
            let mut reader = BufReader::new(stream);
            let mut row = Some(head);
            while let Some(r) = row {
                let (_, offset, next) = snapshot.rows[r];
                let Some(line) = read_line(&mut reader, offset) else { break };
                // The file changed since it was indexed (within the freshness window): the offset now lands on another
                // row. Never play that row's sound: re-index and look again.
                if !first_field_of(&line).eq_ignore_case(alias) {
                    if !retry {
                        return SoundResolution::without_files(SoundState::UnknownAlias);
                    }
                    let fresh = self.rebuilt(snapshot);
                    return self.resolve_in(alias, &fresh, false);
                }
                row = next;
                let fields = split_csv(&line);
                let Some(path) = self.raw_file(&field(&fields, file.columns.file_spec)) else { continue };
                // The preview decodes WAV only; any other kind (and a WAV it can't read, found on play) stays silent.
                if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")) {
                    undecodable += 1;
                    continue;
                }
                // Volumes are 0..100 in the CSVs (blank is full volume).
                let (min, max) =
                    (volume(&field(&fields, file.columns.vol_min)), volume(&field(&fields, file.columns.vol_max)));
                variants.push(SoundVariant { path, volume_min: min.min(max), volume_max: min.max(max) });
            }
        }
        if !variants.is_empty() {
            SoundResolution { state: SoundState::Playable, variants }
        } else if undecodable > 0 {
            SoundResolution::without_files(SoundState::Undecodable)
        } else {
            SoundResolution::without_files(SoundState::NoRawFile)
        }
    }

    /// A FileSpec's file under sound_assets, or `None` when it is empty, missing, or points outside sound_assets.
    fn raw_file(&self, spec: &str) -> Option<PathBuf> {
        if spec.is_empty() {
            return None;
        }
        let as_path = Path::new(spec);
        if as_path.is_absolute() || as_path.has_root() || spec.contains(':') || spec.starts_with(['\\', '/']) {
            return None;
        }
        let mut parts: Vec<&str> = Vec::new();
        for part in spec.split(['\\', '/']) {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop()?; // above sound_assets
                }
                p => parts.push(p),
            }
        }
        if parts.is_empty() {
            return None;
        }
        let mut full = self.sound_assets_dir.clone();
        full.extend(parts);
        full.is_file().then_some(full)
    }
}

fn collect_csvs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => collect_csvs(&path, out),
            Ok(t) if t.is_file() && is_csv(&path) => out.push(path),
            _ => {}
        }
    }
}

fn is_csv(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv"))
}

fn sort_ordinal_ignore_case(paths: &mut [PathBuf]) {
    paths.sort_by_key(|p| p.to_string_lossy().to_uppercase());
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    m.is_file().then(|| Some((m.len(), m.modified().ok()?)))?
}

trait EqIgnoreCase {
    fn eq_ignore_case(&self, other: &str) -> bool;
}

impl EqIgnoreCase for str {
    fn eq_ignore_case(&self, other: &str) -> bool {
        self.to_lowercase() == other.to_lowercase()
    }
}

fn index_file(snapshot: &mut Snapshot, path: &Path) {
    // Shared as `resolve` opens it: Excel keeps a CSV open (for writing) while it is being edited. (Rust opens with
    // every share flag on Windows.)
    let read = || -> std::io::Result<(Vec<u8>, SystemTime)> {
        let mut f = File::open(path)?;
        let written = f.metadata()?.modified()?;
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes)?;
        Ok((bytes, written))
    };
    let Ok((bytes, written)) = read() else {
        // Unreadable now (a scanner or an exclusive lock): left out of `seen`, so the next freshness check (at most
        // once a second, and only when a sound is looked up) tries it again whether or not it changed.
        snapshot.seen.remove(&path_key(path));
        return;
    };
    snapshot.seen.insert(path_key(path), (bytes.len() as u64, written));
    let mut file: Option<usize> = None;
    let mut seen_here: HashSet<String> = HashSet::new();
    // A UTF-8 byte order mark (Excel writes one) is not part of the header's first column.
    let mut start = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    while start < bytes.len() {
        let end = bytes[start..].iter().position(|&b| b == b'\n').map_or(bytes.len(), |p| start + p);
        let name = first_field(&bytes, start, end);
        match file {
            None => {
                // The header (Name,Behavior,Storage,FileSpec,…) comes first; a file without one is not an alias table.
                if name.eq_ignore_ascii_case("Name") {
                    let header = split_csv(String::from_utf8_lossy(&bytes[start..end]).trim_end_matches('\r'));
                    let columns = Columns {
                        file_spec: find(&header, "FileSpec"),
                        vol_min: find(&header, "VolMin"),
                        vol_max: find(&header, "VolMax"),
                    };
                    if columns.file_spec.is_none() {
                        return;
                    }
                    file = Some(snapshot.files.len());
                    snapshot.files.push(IndexedFile { path: path.to_path_buf(), columns });
                } else if !name.is_empty() && !name.starts_with('#') {
                    return;
                }
            }
            Some(file_index) => {
                if !name.is_empty() && !name.starts_with('#') && !name.eq_ignore_ascii_case("Name") {
                    let k = name.to_lowercase();
                    if let Some(&head) = snapshot.names.get(&k) {
                        // Rows of a name in this same file are its random variants; another file defining it again is a copy.
                        if seen_here.contains(&k) {
                            let next = snapshot.rows[head].2;
                            snapshot.rows.push((file_index, start as u64, next));
                            snapshot.rows[head].2 = Some(snapshot.rows.len() - 1);
                        }
                    } else {
                        snapshot.names.insert(k.clone(), snapshot.rows.len());
                        snapshot.rows.push((file_index, start as u64, None));
                        seen_here.insert(k);
                    }
                }
            }
        }
        start = end + 1;
    }
}

/// A line's first field: up to the first comma, or a quoted field read properly (it may hold commas).
fn first_field(bytes: &[u8], start: usize, end: usize) -> String {
    let mut i = start;
    while i < end && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    if i < end && bytes[i] == b'"' {
        let line = String::from_utf8_lossy(&bytes[start..end]);
        return split_csv(line.trim_end_matches('\r'))
            .into_iter()
            .next()
            .map_or_else(String::new, |f| f.trim().to_owned());
    }
    let comma = bytes[start..end].iter().position(|&b| b == b',').map_or(end, |p| start + p);
    String::from_utf8_lossy(&bytes[start..comma]).trim().to_owned()
}

/// [`first_field`] over a line already read, so a row read back is named as it was indexed.
fn first_field_of(line: &str) -> String {
    first_field(line.as_bytes(), 0, line.len())
}

fn find(header: &[String], column: &str) -> Option<usize> {
    header.iter().position(|h| h.trim().eq_ignore_ascii_case(column))
}

fn field(fields: &[String], i: Option<usize>) -> String {
    i.and_then(|i| fields.get(i)).map_or_else(String::new, |f| f.trim().to_owned())
}

fn volume(s: &str) -> f32 {
    s.parse::<f32>().map_or(1.0, |v| (v / 100.0).clamp(0.0, 1.0))
}

fn read_line(reader: &mut BufReader<File>, offset: u64) -> Option<String> {
    reader.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = Vec::with_capacity(256);
    reader.read_until(b'\n', &mut buf).ok()?;
    if buf.last() == Some(&b'\n') {
        buf.pop();
    }
    Some(String::from_utf8_lossy(&buf).trim_end_matches('\r').to_owned())
}

/// One CSV line split into fields (double-quoted fields may hold commas and doubled quotes).
#[must_use]
pub fn split_csv(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' {
            quoted = true;
        } else if c == ',' {
            fields.push(std::mem::take(&mut field));
        } else {
            field.push(c);
        }
    }
    fields.push(field);
    fields
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    struct Install {
        _dir: tempfile::TempDir,
        root: PathBuf,
    }

    impl Install {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().to_path_buf();
            fs::create_dir_all(root.join("share/raw/sound/aliases")).unwrap();
            fs::create_dir_all(root.join("sound_assets")).unwrap();
            Self { _dir: dir, root }
        }

        fn csv(&self, rel: &str, text: &str) {
            let p = self.root.join("share/raw/sound/aliases").join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }

        fn asset(&self, rel: &str) {
            let p = self.root.join("sound_assets").join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"x").unwrap();
        }

        fn index(&self) -> SoundAliasIndex {
            SoundAliasIndex::for_install(&self.root).with_freshness(Duration::ZERO)
        }
    }

    const HEAD: &str = "Name,Behavior,Storage,FileSpec,VolMin,VolMax\r\n";

    #[test]
    fn ap_snd_05_resolves_rows_with_volumes_mapped_to_unit_range() {
        let i = Install::new();
        i.asset("wpn/fire.wav");
        i.csv("a.csv", &format!("{HEAD}wpn_fire,,,wpn/fire.wav,80,40\r\nother,,,x.wav,,\r\n"));
        let r = i.index().resolve("WPN_FIRE");
        assert_eq!(r.state, SoundState::Playable);
        assert_eq!(r.variants.len(), 1);
        assert_eq!(r.variants[0].path, i.root.join("sound_assets").join("wpn").join("fire.wav"));
        assert!((r.variants[0].volume_min - 0.4).abs() < 1e-6 && (r.variants[0].volume_max - 0.8).abs() < 1e-6);
    }

    #[test]
    fn ap_snd_04_a_blank_volume_is_full() {
        let i = Install::new();
        i.asset("a.wav");
        i.csv("a.csv", &format!("{HEAD}s,,,a.wav,,\r\n"));
        let v = &i.index().resolve("s").variants[0];
        assert_eq!((v.volume_min, v.volume_max), (1.0, 1.0));
    }

    #[test]
    fn ap_snd_06_states_unknown_no_raw_file_and_undecodable() {
        let i = Install::new();
        i.asset("a.flac");
        i.csv("a.csv", &format!("{HEAD}noraw,,,missing.wav,,\r\nflac,,,a.flac,,\r\n"));
        let x = i.index();
        assert_eq!(x.resolve("nope").state, SoundState::UnknownAlias);
        assert_eq!(x.resolve("noraw").state, SoundState::NoRawFile);
        assert_eq!(x.resolve("flac").state, SoundState::Undecodable);
    }

    #[test]
    fn ap_snd_06_rooted_and_escaping_file_specs_are_rejected() {
        let i = Install::new();
        i.asset("ok.wav");
        fs::write(i.root.join("outside.wav"), b"x").unwrap();
        i.csv(
            "a.csv",
            &format!(
                "{HEAD}up,,,../outside.wav,,\r\nabs,,,{}/outside.wav,,\r\nrooted,,,\\outside.wav,,\r\nthrough,,,sub/../ok.wav,,\r\n",
                i.root.display()
            ),
        );
        let x = i.index();
        for a in ["up", "abs", "rooted"] {
            assert_eq!(x.resolve(a).state, SoundState::NoRawFile, "{a}");
        }
        assert_eq!(x.resolve("through").state, SoundState::Playable);
    }

    #[test]
    fn ap_snd_05_top_level_csvs_are_indexed_before_subfolders_and_the_first_definition_wins() {
        let i = Install::new();
        i.asset("live.wav");
        i.asset("old.wav");
        i.csv("backup/a.csv", &format!("{HEAD}s,,,old.wav,,\r\n"));
        i.csv("z.csv", &format!("{HEAD}s,,,live.wav,,\r\n"));
        let r = i.index().resolve("s");
        assert_eq!(r.variants.len(), 1);
        assert!(r.variants[0].path.ends_with("live.wav"));
    }

    #[test]
    fn ap_snd_05_rows_of_a_name_in_one_file_are_its_variants() {
        let i = Install::new();
        for n in ["a", "b", "c"] {
            i.asset(&format!("{n}.wav"));
        }
        i.csv("a.csv", &format!("{HEAD}s,,,a.wav,,\r\ns,,,b.wav,,\r\ns,,,c.wav,,\r\n"));
        let r = i.index().resolve("s");
        let names: Vec<_> =
            r.variants.iter().map(|v| v.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        // The chain C# builds puts the head first, then the later rows newest first.
        assert_eq!(names, ["a.wav", "c.wav", "b.wav"]);
    }

    #[test]
    fn ap_snd_05_a_bom_comments_quotes_and_a_non_alias_csv_are_handled() {
        let i = Install::new();
        i.asset("a.wav");
        i.csv("a.csv", &format!("\u{feff}# comment\r\n{HEAD}# note\r\n\"has,comma\",,,a.wav,,\r\n"));
        i.csv("b.csv", "just,some,other,table\r\nrow,1,2,3\r\n");
        let x = i.index();
        assert_eq!(x.resolve("has,comma").state, SoundState::Playable);
        assert_eq!(x.resolve("row").state, SoundState::UnknownAlias);
        assert_eq!(x.stats().files, 1);
    }

    #[test]
    fn ap_snd_05_a_changed_csv_rebuilds_the_index_before_the_next_lookup() {
        let i = Install::new();
        i.asset("a.wav");
        i.csv("a.csv", &format!("{HEAD}one,,,a.wav,,\r\n"));
        let x = i.index();
        assert_eq!(x.resolve("two").state, SoundState::UnknownAlias);
        assert_eq!(x.builds(), 1);
        i.csv("a.csv", &format!("{HEAD}one,,,a.wav,,\r\ntwo,,,a.wav,,\r\n"));
        assert_eq!(x.resolve("two").state, SoundState::Playable);
        assert_eq!(x.builds(), 2);
        i.csv("b.csv", &format!("{HEAD}three,,,a.wav,,\r\n")); // added
        assert_eq!(x.resolve("three").state, SoundState::Playable);
        fs::remove_file(i.root.join("share/raw/sound/aliases/b.csv")).unwrap(); // removed
        assert_eq!(x.resolve("three").state, SoundState::UnknownAlias);
    }

    #[test]
    fn ap_snd_05_a_stale_offset_never_plays_the_wrong_row() {
        let i = Install::new();
        i.asset("a.wav");
        i.csv("a.csv", &format!("{HEAD}first,,,a.wav,,\r\nsecond,,,a.wav,,\r\n"));
        // Long freshness: the lookup will not notice the rewrite by stamp, only by the row at the offset.
        let x = SoundAliasIndex::for_install(&i.root).with_freshness(Duration::from_secs(3600));
        assert_eq!(x.resolve("second").state, SoundState::Playable);
        i.csv(
            "a.csv",
            &format!(
                "{HEAD}inserted_name_that_shifts_every_offset,,,a.wav,,\r\nfirst,,,a.wav,,\r\nsecond,,,a.wav,,\r\n"
            ),
        );
        assert_eq!(x.resolve("second").state, SoundState::Playable);
        assert_eq!(x.builds(), 2);
        i.csv("a.csv", &format!("{HEAD}x,,,a.wav,,\r\n"));
        assert_eq!(x.resolve("second").state, SoundState::UnknownAlias);
    }

    #[test]
    fn ap_snd_05_no_install_folder_is_just_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let x = SoundAliasIndex::for_install(dir.path());
        assert_eq!(x.resolve("anything").state, SoundState::UnknownAlias);
    }

    #[test]
    fn csv_split_handles_quotes() {
        assert_eq!(split_csv("a,\"b,c\",\"d\"\"e\",,"), ["a", "b,c", "d\"e", "", ""]);
    }
}
