//! The sound alias CSVs (`share/raw/sound/aliases`), indexed by name only (C# `SoundAliasIndex`, AP-SND-05, AP-SND-06):
//! each name maps to the byte offsets of its rows in the first file that defines it, so the ~17 MB of CSVs is never
//! held in memory. Rows are read back on demand ([`SoundAliasIndex::resolve`]) for the few aliases an anim uses.
//! Top-level CSVs are indexed before subfolders, so a copy in a backup folder never shadows the live one. Built once,
//! lazily (the caller runs it off the UI thread); rebuilt when a CSV is added, removed or changed (checked at most once
//! per freshness interval, before a lookup).
//!
//! 0.4.4 kept the shared index in a static per install; here the caller owns the index and shares it by `Arc`.
//!
//! What a row resolves to (checked against the 101 CSVs, ~107k rows and 285 templates of a real modding install):
//!
//! * VolMin / VolMax: 0..100, read as linear gain /100 (the engine's own curve is not public: approximate). Blank
//!   takes the row's Template value (`share/raw/sound/templates`, which only sets volume and pitch), else 100.
//! * PitchMin / PitchMax: cents (−200..200 is ±2 semitones; 1 and 100.06 are common). Blank takes the template's,
//!   else 0. Applied as a playback rate within ±[`PITCH_LIMIT_CENTS`]; beyond is clamped and flagged.
//! * Probability: the chance (0..1, blank 1) a trigger plays. Every alias in that install gives all its variants the
//!   same value (0.5 on gear rattles, 0.9 on some foley), so the preview rolls it after picking a variant. There is
//!   no selection-weight column: variants weigh 1 each, as the C# preview picked them.
//! * StartDelay: milliseconds (blank 0), at most [`MAX_START_DELAY_MS`].
//! * Looping: `looping` (any case) loops; anything else plays once.
//! * Secondary aliases, fades, sustain and release files and StopAlias are not played: the row is flagged with what
//!   is left out. Everything mixes in 2D (no distance, pan, reverb, bus or ducking).

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead as _, BufReader, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use crate::marker::{MAX_START_DELAY_MS, PITCH_LIMIT_CENTS, SoundState, SoundVariant};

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

#[derive(Clone, Copy, Default)]
struct Columns {
    file_spec: Option<usize>,
    vol_min: Option<usize>,
    vol_max: Option<usize>,
    pitch_min: Option<usize>,
    pitch_max: Option<usize>,
    probability: Option<usize>,
    start_delay: Option<usize>,
    looping: Option<usize>,
    template: Option<usize>,
    secondary: Option<usize>,
    fade_in: Option<usize>,
    fade_out: Option<usize>,
    sustain: Option<usize>,
    release: Option<usize>,
    stop_alias: Option<usize>,
}

impl Columns {
    fn of(header: &[String]) -> Self {
        Self {
            file_spec: find(header, "FileSpec"),
            vol_min: find(header, "VolMin"),
            vol_max: find(header, "VolMax"),
            pitch_min: find(header, "PitchMin"),
            pitch_max: find(header, "PitchMax"),
            probability: find(header, "Probability"),
            start_delay: find(header, "StartDelay"),
            looping: find(header, "Looping"),
            template: find(header, "Template"),
            secondary: find(header, "Secondary"),
            fade_in: find(header, "FadeIn"),
            fade_out: find(header, "FadeOut"),
            sustain: find(header, "FileSpecSustain"),
            release: find(header, "FileSpecRelease"),
            stop_alias: find(header, "StopAlias"),
        }
    }
}

/// The settings a sound template gives the aliases that name it (templates only set volume and pitch).
#[derive(Clone, Debug, Default)]
struct Template {
    vol_min: String,
    vol_max: String,
    pitch_min: String,
    pitch_max: String,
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
    /// Lower-cased template name -> its settings (the first definition wins).
    templates: HashMap<String, Template>,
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
    /// Sound templates indexed.
    pub templates: usize,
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
    templates_dir: PathBuf,
    sound_assets_dir: PathBuf,
    freshness: Duration,
    inner: Mutex<Inner>,
    rebuild_gate: Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SoundAliasIndex {
    /// An index over `aliases_dir` whose rows point into `sound_assets_dir`; templates are read from the sibling
    /// `templates` folder.
    #[must_use]
    pub fn new(aliases_dir: impl Into<PathBuf>, sound_assets_dir: impl Into<PathBuf>) -> Self {
        let aliases_dir = aliases_dir.into();
        let templates_dir = aliases_dir.parent().map_or_else(|| PathBuf::from("templates"), |p| p.join("templates"));
        Self {
            aliases_dir,
            templates_dir,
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

    /// Reads sound templates from `dir` instead.
    #[must_use]
    pub fn with_templates_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.templates_dir = dir.into();
        self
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
        for path in csvs_under(&self.templates_dir) {
            index_templates(&mut snapshot, &path);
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
            templates: snapshot.templates.len(),
        };
        snapshot
    }

    /// The CSVs in index order: top level first, then each subfolder; an unreadable folder is skipped.
    fn csv_files(&self) -> Vec<PathBuf> {
        csvs_under(&self.aliases_dir)
    }

    /// Every CSV a build reads: the aliases, then the templates.
    fn watched_files(&self) -> Vec<PathBuf> {
        let mut files = self.csv_files();
        files.extend(csvs_under(&self.templates_dir));
        files
    }
}

/// The CSVs of `root` in index order: top level first, then each subfolder; an unreadable folder is skipped.
fn csvs_under(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else { return files };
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

impl SoundAliasIndex {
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
        let files = self.watched_files();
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
                let template = snapshot.templates.get(&field(&fields, file.columns.template).to_lowercase());
                variants.push(variant_of(path, &fields, &file.columns, template));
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
                    let columns = Columns::of(&header);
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

/// A row's playback description: its own values, a blank taking the template's, then the defaults.
fn variant_of(path: PathBuf, fields: &[String], c: &Columns, template: Option<&Template>) -> SoundVariant {
    let own = |i| field(fields, i);
    let or_template = |i, pick: fn(&Template) -> &str| {
        let v = own(i);
        if v.is_empty() { template.map_or_else(String::new, |t| pick(t).to_owned()) } else { v }
    };
    let mut flags = Vec::new();
    let (min, max) = (
        volume(&or_template(c.vol_min, |t| &t.vol_min), &mut flags),
        volume(&or_template(c.vol_max, |t| &t.vol_max), &mut flags),
    );
    let (lo, hi) = (
        cents(&or_template(c.pitch_min, |t| &t.pitch_min), &mut flags),
        cents(&or_template(c.pitch_max, |t| &t.pitch_max), &mut flags),
    );
    let chance = own(c.probability).parse::<f32>().ok().filter(|v| v.is_finite()).map_or(1.0, |v| v.clamp(0.0, 1.0));
    let delay =
        own(c.start_delay).parse::<f32>().ok().filter(|v| v.is_finite()).map_or(0, |v| v.max(0.0).round() as u64);
    if delay > u64::from(MAX_START_DELAY_MS) {
        push_once(&mut flags, "start delay clamped to 10 s");
    }
    let looping = own(c.looping).eq_ignore_ascii_case("looping");
    for (column, what) in [
        (c.secondary, "secondary alias not played"),
        (c.sustain, "sustain/release files not played"),
        (c.release, "sustain/release files not played"),
        (c.stop_alias, "stop alias not played"),
    ] {
        if !own(column).is_empty() {
            push_once(&mut flags, what);
        }
    }
    let fades = [c.fade_in, c.fade_out].into_iter().any(|i| own(i).parse::<f32>().is_ok_and(|v| v > 0.0));
    if fades {
        push_once(&mut flags, "fades not applied");
    }
    SoundVariant {
        path,
        volume_min: min.min(max),
        volume_max: min.max(max),
        pitch_min: lo.min(hi),
        pitch_max: lo.max(hi),
        chance,
        weight: 1.0,
        start_delay_ms: delay.min(u64::from(MAX_START_DELAY_MS)) as u32,
        looping,
        approximations: flags,
    }
}

fn push_once(flags: &mut Vec<&'static str>, what: &'static str) {
    if !flags.contains(&what) {
        flags.push(what);
    }
}

/// Volumes are 0..100 in the CSVs (blank, or anything that isn't a number, is full volume).
fn volume(s: &str, flags: &mut Vec<&'static str>) -> f32 {
    match s.parse::<f32>() {
        Ok(v) if v.is_finite() => {
            if !(0.0..=100.0).contains(&v) {
                push_once(flags, "volume outside 0..100 clamped");
            }
            (v / 100.0).clamp(0.0, 1.0)
        }
        _ => 1.0,
    }
}

/// Pitch in cents (blank is none), clamped to the supported range.
fn cents(s: &str, flags: &mut Vec<&'static str>) -> f32 {
    match s.parse::<f32>() {
        Ok(v) if v.is_finite() => {
            if v.abs() > PITCH_LIMIT_CENTS {
                push_once(flags, "pitch clamped to two octaves");
            }
            v.clamp(-PITCH_LIMIT_CENTS, PITCH_LIMIT_CENTS)
        }
        _ => 0.0,
    }
}

/// Reads a sound template CSV (Name, …, VolMin, VolMax, …, PitchMin, PitchMax, …) into the snapshot.
fn index_templates(snapshot: &mut Snapshot, path: &Path) {
    let Ok(bytes) = std::fs::read(path) else {
        snapshot.seen.remove(&path_key(path));
        return;
    };
    if let Some(s) = stamp(path) {
        snapshot.seen.insert(path_key(path), s);
    }
    let text = String::from_utf8_lossy(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes)).into_owned();
    let mut header: Option<Vec<String>> = None;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        let fields = split_csv(line);
        let name = fields.first().map_or("", |f| f.trim());
        if name.is_empty() || name.starts_with('#') {
            continue;
        }
        let Some(h) = &header else {
            if !name.eq_ignore_ascii_case("Name") {
                return;
            }
            header = Some(fields);
            continue;
        };
        if name.eq_ignore_ascii_case("Name") {
            continue;
        }
        let get = |column: &str| field(&fields, find(h, column));
        snapshot.templates.entry(name.to_lowercase()).or_insert_with(|| Template {
            vol_min: get("VolMin"),
            vol_max: get("VolMax"),
            pitch_min: get("PitchMin"),
            pitch_max: get("PitchMax"),
        });
    }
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

    const FULL: &str = "Name,FileSpec,Template,VolMin,VolMax,PitchMin,PitchMax,Probability,StartDelay,Looping,Secondary,FadeIn,FadeOut,FileSpecSustain,StopAlias\r\n";

    #[test]
    fn pitch_is_cents_probability_a_chance_delay_milliseconds_and_looping_a_word() {
        let i = Install::new();
        i.asset("a.wav");
        i.csv(
            "a.csv",
            &format!(
                "{FULL}s,a.wav,,75,95,200,-200,0.5,125,LOOPING,,,,,\r\nplain,a.wav,,,,,,,,nonlooping,,,,,\r\nwild,a.wav,,150,-5,9000,1,7,99999,,,,,,\r\n"
            ),
        );
        let x = i.index();
        let v = &x.resolve("s").variants[0];
        assert_eq!((v.volume_min, v.volume_max), (0.75, 0.95));
        assert_eq!((v.pitch_min, v.pitch_max), (-200.0, 200.0), "min and max swap into order");
        assert_eq!((v.chance, v.weight, v.start_delay_ms, v.looping), (0.5, 1.0, 125, true));
        assert!(v.approximations.is_empty());
        let p = &x.resolve("plain").variants[0];
        assert_eq!(
            (p.volume_min, p.pitch_min, p.pitch_max, p.chance, p.start_delay_ms, p.looping),
            (1.0, 0.0, 0.0, 1.0, 0, false)
        );
        let w = &x.resolve("wild").variants[0];
        assert_eq!((w.volume_min, w.volume_max), (0.0, 1.0));
        assert_eq!(
            (w.pitch_min, w.pitch_max, w.chance, w.start_delay_ms),
            (1.0, PITCH_LIMIT_CENTS, 1.0, MAX_START_DELAY_MS)
        );
        assert_eq!(
            w.approximations,
            ["volume outside 0..100 clamped", "pitch clamped to two octaves", "start delay clamped to 10 s"]
        );
    }

    #[test]
    fn a_blank_volume_or_pitch_takes_the_templates_and_a_set_one_keeps_its_own() {
        let i = Install::new();
        i.asset("a.wav");
        let templates = i.root.join("share/raw/sound/templates");
        fs::create_dir_all(&templates).unwrap();
        fs::write(
            templates.join("t.csv"),
            "Name,FileSpec,Template,VolMin,VolMax,PitchMin,PitchMax\r\nUIN_MOD,,,86,86,-50,50\r\nuin_mod,,,1,1,0,0\r\n",
        )
        .unwrap();
        i.csv("a.csv", &format!("{FULL}t,a.wav,uin_mod,,,,,,,,,,,,\r\nown,a.wav,UIN_MOD,40,40,,,,,,,,,,\r\nmissing,a.wav,nope,,,,,,,,,,,,\r\n"));
        let x = i.index();
        let t = &x.resolve("t").variants[0];
        assert_eq!(
            (t.volume_min, t.volume_max, t.pitch_min, t.pitch_max),
            (0.86, 0.86, -50.0, 50.0),
            "first definition wins"
        );
        let own = &x.resolve("own").variants[0];
        assert_eq!((own.volume_min, own.pitch_min), (0.4, -50.0));
        assert_eq!(x.resolve("missing").variants[0].volume_min, 1.0, "an unknown template is the defaults");
        assert_eq!(x.stats().templates, 1);
        // A template edit is a rebuild like an alias edit.
        fs::write(templates.join("t.csv"), "Name,VolMin,VolMax\r\nuin_mod,50,50\r\n").unwrap();
        assert_eq!(x.resolve("t").variants[0].volume_min, 0.5);
        assert_eq!(x.builds(), 2);
    }

    #[test]
    fn what_the_preview_leaves_out_is_flagged_on_the_row() {
        let i = Install::new();
        i.asset("a.wav");
        i.csv(
            "a.csv",
            &format!("{FULL}s,a.wav,,,,,,,,,sec_alias,150,0,loop.wav,stop_me\r\nquiet,a.wav,,,,,,,,,,0,0,,\r\n"),
        );
        let x = i.index();
        assert_eq!(
            x.resolve("s").variants[0].approximations,
            [
                "secondary alias not played",
                "sustain/release files not played",
                "stop alias not played",
                "fades not applied"
            ]
        );
        assert!(x.resolve("quiet").variants[0].approximations.is_empty(), "zero fades are none");
    }

    #[test]
    fn csv_split_handles_quotes() {
        assert_eq!(split_csv("a,\"b,c\",\"d\"\"e\",,"), ["a", "b,c", "d\"e", "", ""]);
    }
}
