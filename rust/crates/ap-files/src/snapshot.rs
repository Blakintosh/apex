//! The install's index as the last launch read it, kept in Apex's own data folder so the next launch doesn't read
//! every GDT again (a full install is 3,700 files and 800 MB; its index is a few MB).
//!
//! What is kept per GDT is exactly what the load hands the store ([`GdtLoad`]: the content stamp and each asset's
//! name, header and body range, the `.gdtx` the same way) plus each file's [`Mark`], its length and last-write time
//! when it was read. A launch trusts an entry only when the file's mark is still the same; any other file (changed,
//! or written so close to the snapshot that its time can't tell) is read and indexed again, and one that is gone is
//! left out. So what the store is given is what a full load would give it for the same catalog. GDTs added to the
//! install since are found by the folder walk, which runs behind it ([`missing_from`]).
//!
//! The content stamp still decides what a save may overwrite: it is the hash of the bytes the index was made from,
//! and a save compares it with the file itself. A snapshot that is damaged, from another version, install or code
//! page reads as none.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ap_gdt::encoding::GdtEncoding;
use ap_gdt::index::{Header, IndexedAsset};
use ap_gdt::stamp::Stamp;
use ap_model::store::{GdtLoad, SidecarLoad};

use crate::catalog::GdtSource;
use crate::guard::WriteGuard;
use crate::load::Unreadable;

const MAGIC: &[u8; 8] = b"APEXIDX\x01";
/// Bump when the layout, or what the indexer produces for the same bytes, changes.
const VERSION: u32 = 1;
/// A file written this close to (or after) the snapshot is read again: its time alone can't show a later write.
const RACY: Duration = Duration::from_secs(2);

/// A file's length and last-write time (100 ns units since 1970), as read from the open file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub len: u64,
    pub modified: u64,
}

fn ticks(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_nanos() / 100).unwrap_or(u64::MAX))
}

impl Mark {
    #[must_use]
    pub fn new(len: u64, modified: SystemTime) -> Mark {
        Mark { len, modified: ticks(modified) }
    }

    /// The file's mark now; `None` when it isn't there (or can't be asked).
    #[must_use]
    pub fn of(path: &Path) -> Option<Mark> {
        let meta = std::fs::metadata(path).ok()?;
        meta.is_file().then(|| Mark::new(meta.len(), meta.modified().unwrap_or(UNIX_EPOCH)))
    }
}

/// One GDT of the snapshot.
#[derive(Clone, Debug)]
pub struct Entry {
    pub load: GdtLoad,
    /// `None`: the file couldn't be read (it is listed with no assets); always read again.
    pub mark: Option<Mark>,
    /// The `.gdtx`'s mark; `None` when there was none.
    pub sidecar_mark: Option<Mark>,
}

/// The index of one install under one code page.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub root: PathBuf,
    pub encoding: String,
    /// When it was put together (100 ns units since 1970).
    pub written: u64,
    /// In catalog order.
    pub entries: Vec<Entry>,
}

// ── Bytes ───────────────────────────────────────────────────────────────────

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_len(out: &mut Vec<u8>, n: usize) -> Option<()> {
    put_u32(out, u32::try_from(n).ok()?);
    Some(())
}

fn put_str(out: &mut Vec<u8>, s: &str) -> Option<()> {
    put_len(out, s.len())?;
    out.extend_from_slice(s.as_bytes());
    Some(())
}

fn put_mark(out: &mut Vec<u8>, mark: Option<Mark>) {
    match mark {
        Some(m) => {
            out.push(1);
            put_u64(out, m.len);
            put_u64(out, m.modified);
        }
        None => out.push(0),
    }
}

fn put_stamp(out: &mut Vec<u8>, stamp: Option<Stamp>) {
    match stamp {
        Some(s) => {
            out.push(1);
            put_u64(out, s.length);
            out.extend_from_slice(&s.hash.to_le_bytes());
        }
        None => out.push(0),
    }
}

fn put_assets(out: &mut Vec<u8>, assets: &[IndexedAsset]) -> Option<()> {
    put_len(out, assets.len())?;
    for a in assets {
        let (tag, text) = match &a.kind {
            Header::Type(t) => (0u8, t),
            Header::Parent(p) => (1u8, p),
        };
        out.push(tag);
        put_str(out, &a.name)?;
        put_str(out, text)?;
        for at in [a.header.start, a.header.end, a.body.start, a.body.end] {
            put_len(out, at)?;
        }
    }
    Some(())
}

/// One entry's bytes, so a load can put its snapshot together file by file as it reads them. `None` when something
/// doesn't fit the layout (a file over 4 GB, which is no GDT).
#[must_use]
pub fn encode_entry(e: &Entry) -> Option<Vec<u8>> {
    encode_load(&e.load, e.mark, e.sidecar_mark)
}

/// [`encode_entry`] for a load and its marks held apart.
#[must_use]
pub fn encode_load(load: &GdtLoad, mark: Option<Mark>, sidecar_mark: Option<Mark>) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(64 + load.assets.len() * 64);
    put_str(&mut out, &load.name)?;
    put_str(&mut out, &load.path.as_ref()?.to_string_lossy())?;
    put_stamp(&mut out, load.stamp);
    put_mark(&mut out, mark);
    put_assets(&mut out, &load.assets)?;
    match &load.sidecar {
        Some(x) => {
            out.push(1);
            put_str(&mut out, &x.path.to_string_lossy())?;
            put_stamp(&mut out, x.stamp);
            put_mark(&mut out, sidecar_mark);
            put_assets(&mut out, &x.assets)?;
        }
        None => out.push(0),
    }
    Some(out)
}

/// A snapshot put together as a full load reads the install, a drain at a time.
#[derive(Default)]
pub struct Collector {
    entries: Vec<Vec<u8>>,
    failed: bool,
}

impl Collector {
    /// The next files of the load, in catalog order.
    pub fn add(&mut self, loads: &[GdtLoad], marks: &[(Option<Mark>, Option<Mark>)]) {
        if loads.len() != marks.len() {
            self.failed = true;
        }
        for (load, (mark, sidecar_mark)) in loads.iter().zip(marks) {
            match encode_load(load, *mark, *sidecar_mark) {
                Some(bytes) => self.entries.push(bytes),
                None => self.failed = true,
            }
        }
    }

    /// The snapshot file's bytes; `began` is when the load started reading. `None` when an entry didn't fit.
    #[must_use]
    pub fn finish(self, root: &Path, enc: GdtEncoding, began: SystemTime) -> Option<Vec<u8>> {
        if self.failed {
            return None;
        }
        assemble(root, enc, began, &self.entries)
    }
}

/// A whole snapshot file from entries encoded with [`encode_entry`], in catalog order.
#[must_use]
pub fn assemble(root: &Path, enc: GdtEncoding, written: SystemTime, entries: &[Vec<u8>]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(64 + entries.iter().map(Vec::len).sum::<usize>());
    out.extend_from_slice(MAGIC);
    put_u32(&mut out, VERSION);
    put_str(&mut out, &root.to_string_lossy())?;
    put_str(&mut out, enc.name())?;
    put_u64(&mut out, ticks(written));
    put_len(&mut out, entries.len())?;
    for e in entries {
        out.extend_from_slice(e);
    }
    let sum = xxhash_rust::xxh3::xxh3_64(&out);
    put_u64(&mut out, sum);
    Some(out)
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let got = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(got)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn len(&mut self) -> Option<usize> {
        usize::try_from(self.u32()?).ok()
    }

    fn string(&mut self) -> Option<String> {
        let n = self.len()?;
        std::str::from_utf8(self.take(n)?).ok().map(str::to_owned)
    }

    fn mark(&mut self) -> Option<Option<Mark>> {
        Some(match self.u8()? {
            0 => None,
            _ => Some(Mark { len: self.u64()?, modified: self.u64()? }),
        })
    }

    fn stamp(&mut self) -> Option<Option<Stamp>> {
        Some(match self.u8()? {
            0 => None,
            _ => Some(Stamp { length: self.u64()?, hash: u128::from_le_bytes(self.take(16)?.try_into().ok()?) }),
        })
    }

    fn assets(&mut self) -> Option<Vec<IndexedAsset>> {
        let n = self.len()?;
        // Each asset is at least 25 bytes: a count the file can't hold is a damaged file, not a reason to allocate.
        if n > self.bytes.len().saturating_sub(self.at) / 25 {
            return None;
        }
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            let tag = self.u8()?;
            let name = self.string()?;
            let text = self.string()?;
            let kind = if tag == 0 { Header::Type(text) } else { Header::Parent(text) };
            let (hs, he, bs, be) = (self.len()?, self.len()?, self.len()?, self.len()?);
            if hs > he || bs > be {
                return None;
            }
            out.push(IndexedAsset { name, kind, header: hs..he, body: bs..be });
        }
        Some(out)
    }

    fn entry(&mut self) -> Option<Entry> {
        let name = self.string()?;
        let path = PathBuf::from(self.string()?);
        let stamp = self.stamp()?;
        let mark = self.mark()?;
        let assets = self.assets()?;
        let (sidecar, sidecar_mark) = match self.u8()? {
            0 => (None, None),
            _ => {
                let path = PathBuf::from(self.string()?);
                let stamp = self.stamp()?;
                let mark = self.mark()?;
                (Some(SidecarLoad { path, stamp, assets: self.assets()?, recovered: false }), mark)
            }
        };
        Some(Entry { load: GdtLoad { name, path: Some(path), stamp, assets, sidecar }, mark, sidecar_mark })
    }
}

impl Snapshot {
    /// Reads a snapshot file's bytes. `None` for anything that isn't a whole snapshot of this version.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Snapshot> {
        let body = bytes.get(..bytes.len().checked_sub(8)?)?;
        let sum = u64::from_le_bytes(bytes.get(body.len()..)?.try_into().ok()?);
        if xxhash_rust::xxh3::xxh3_64(body) != sum {
            return None;
        }
        let mut c = Cursor { bytes: body, at: 0 };
        if c.take(MAGIC.len())? != MAGIC || c.u32()? != VERSION {
            return None;
        }
        let root = PathBuf::from(c.string()?);
        let encoding = c.string()?;
        let written = c.u64()?;
        let n = c.len()?;
        if n > body.len() {
            return None;
        }
        let mut entries = Vec::with_capacity(n);
        for _ in 0..n {
            entries.push(c.entry()?);
        }
        (c.at == body.len()).then_some(Snapshot { root, encoding, written, entries })
    }

    /// The whole file for these entries.
    #[must_use]
    pub fn encode(&self, enc: GdtEncoding) -> Option<Vec<u8>> {
        let entries: Vec<Vec<u8>> = self.entries.iter().map(encode_entry).collect::<Option<_>>()?;
        assemble(&self.root, enc, UNIX_EPOCH + Duration::from_nanos(self.written.saturating_mul(100)), &entries)
    }
}

/// Where the snapshot of the install at `root` under `enc` is kept: `<local>\index\<hash>.bin`.
#[must_use]
pub fn file_for(local: &Path, root: &Path, enc: GdtEncoding) -> PathBuf {
    let key = format!("{}|{}", root.to_string_lossy().to_lowercase(), enc.name());
    local.join("index").join(format!("{:016x}.bin", xxhash_rust::xxh3::xxh3_64(key.as_bytes())))
}

/// The snapshot in `file`, when it is one of `root` under `enc`.
#[must_use]
pub fn read(file: &Path, root: &Path, enc: GdtEncoding) -> Option<Snapshot> {
    let snapshot = Snapshot::decode(&std::fs::read(file).ok()?)?;
    let same_root = snapshot.root.to_string_lossy().eq_ignore_ascii_case(&root.to_string_lossy());
    (same_root && snapshot.encoding == enc.name()).then_some(snapshot)
}

/// Writes a snapshot file's bytes beside where it goes, then moves it into place, so a launch never reads half of
/// one. Failing is harmless (the next launch reads the GDTs).
///
/// # Errors
/// The folder can't be made or the file can't be written or moved.
pub fn write(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut temp = file.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    std::fs::write(&temp, bytes)?;
    std::fs::rename(&temp, file)
}

// ── A launch from a snapshot ────────────────────────────────────────────────

/// What a snapshot gave a launch.
pub struct Checked {
    /// In the snapshot's (catalog) order: kept entries as they were, changed files as read now, gone files left out.
    pub entries: Vec<Entry>,
    pub unreadable: Vec<Unreadable>,
    /// Files read again because their mark differed (0 with `dropped` 0: the snapshot on disk is still right).
    pub reread: usize,
    /// Files that are gone.
    pub dropped: usize,
}

enum Verdict {
    Keep,
    Gone,
    Reread(Box<Entry>, Option<Unreadable>),
}

fn racy(mark: Mark, written: u64) -> bool {
    let window = u64::try_from(RACY.as_nanos() / 100).unwrap_or(u64::MAX);
    mark.modified.saturating_add(window) >= written
}

fn verdict(e: &Entry, written: u64, enc: GdtEncoding, guard: &WriteGuard) -> Verdict {
    let Some(path) = e.load.path.as_deref() else { return Verdict::Gone };
    let Some(now) = Mark::of(path) else { return Verdict::Gone };
    let sidecar_now = Mark::of(&ap_model::sidecar::path_for(path));
    let same = e.mark == Some(now) && e.sidecar_mark == sidecar_now;
    if same && !racy(now, written) && !sidecar_now.is_some_and(|m| racy(m, written)) {
        return Verdict::Keep;
    }
    let source = GdtSource { full_path: path.to_path_buf(), relative_name: e.load.name.clone() };
    let (entry, bad) = crate::sources::load_entry(&source, enc, guard);
    Verdict::Reread(Box::new(entry), bad)
}

/// Checks every file of `snapshot` against the disk, on all cores, and reads again the ones that changed.
#[must_use]
pub fn check(snapshot: Snapshot, enc: GdtEncoding, guard: &WriteGuard) -> Checked {
    let written = snapshot.written;
    let entries = snapshot.entries;
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().max(2)).min(entries.len().max(1));
    let next = AtomicUsize::new(0);
    let mut verdicts: Vec<(usize, Verdict)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(e) = entries.get(i) else { break };
                        match verdict(e, written, enc, guard) {
                            Verdict::Keep => {}
                            v => mine.push((i, v)),
                        }
                    }
                    mine
                })
            })
            .collect();
        workers.into_iter().filter_map(|w| w.join().ok()).flatten().collect()
    });
    verdicts.sort_by_key(|(i, _)| *i);
    let mut out = Checked { entries: Vec::with_capacity(entries.len()), unreadable: Vec::new(), reread: 0, dropped: 0 };
    let mut verdicts = verdicts.into_iter().peekable();
    for (i, entry) in entries.into_iter().enumerate() {
        match verdicts.next_if(|(at, _)| *at == i) {
            None | Some((_, Verdict::Keep)) => out.entries.push(entry),
            Some((_, Verdict::Gone)) => out.dropped += 1,
            Some((_, Verdict::Reread(now, bad))) => {
                out.reread += 1;
                out.unreadable.extend(bad);
                out.entries.push(*now);
            }
        }
    }
    out
}

/// What a launch got from the snapshot on disk.
pub struct Launch {
    /// What the store is given, in catalog order.
    pub loads: Vec<GdtLoad>,
    pub unreadable: Vec<Unreadable>,
    /// The files it holds, for [`missing_from`] once the folders have been walked.
    pub paths: Vec<PathBuf>,
    /// The snapshot as it should be on disk now, when files had changed or gone; `None`: it is still right.
    pub rewrite: Option<Vec<u8>>,
    /// Files read again, and files gone.
    pub reread: usize,
    pub dropped: usize,
}

/// Reads the snapshot in `file` and checks it against the disk ([`check`]). `None` when there is no usable snapshot:
/// the caller reads the install in full. `now` is the time before any file is looked at.
#[must_use]
pub fn launch(file: &Path, root: &Path, enc: GdtEncoding, guard: &WriteGuard, now: SystemTime) -> Option<Launch> {
    let checked = check(read(file, root, enc)?, enc, guard);
    let rewrite = if checked.reread > 0 || checked.dropped > 0 {
        let entries: Option<Vec<Vec<u8>>> = checked.entries.iter().map(encode_entry).collect();
        entries.and_then(|e| assemble(root, enc, now, &e))
    } else {
        None
    };
    let paths = checked.entries.iter().filter_map(|e| e.load.path.clone()).collect();
    Some(Launch {
        loads: checked.entries.into_iter().map(|e| e.load).collect(),
        unreadable: checked.unreadable,
        paths,
        rewrite,
        reread: checked.reread,
        dropped: checked.dropped,
    })
}

/// The GDTs of `catalog` that `entries` doesn't have (added to the install since the snapshot), in catalog order,
/// and whether the two list the same files in the same order.
#[must_use]
pub fn missing_from(catalog: &[GdtSource], entries: &[PathBuf]) -> (Vec<GdtSource>, bool) {
    let key = |p: &Path| p.to_string_lossy().to_lowercase();
    let known: HashSet<String> = entries.iter().map(|p| key(p)).collect();
    let missing: Vec<GdtSource> = catalog.iter().filter(|s| !known.contains(&key(&s.full_path))).cloned().collect();
    let same = catalog.len() == entries.len() && catalog.iter().zip(entries).all(|(s, p)| key(&s.full_path) == key(p));
    (missing, same)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn enc() -> GdtEncoding {
        GdtEncoding::for_code_page(1252)
    }

    fn gdt(names: &[&str]) -> String {
        let mut text = String::from("{\r\n");
        for n in names {
            text.push_str(&format!("\t\"{n}\" ( \"weapon.gdf\" )\r\n\t{{\r\n\t\t\"k\" \"{n}\"\r\n\t}}\r\n"));
        }
        text.push_str("}\r\n");
        text
    }

    /// An install of three GDTs (one with a `.gdtx`), loaded and kept as a snapshot written `age` ago.
    fn install(age: Duration) -> (tempfile::TempDir, Vec<GdtSource>, Snapshot) {
        let dir = tempfile::tempdir().unwrap();
        let mut sources = Vec::new();
        for (i, names) in [&["a", "b"][..], &["c"], &["d", "e", "f"]].iter().enumerate() {
            let full = dir.path().join(format!("f{i}.gdt"));
            fs::write(&full, gdt(names)).unwrap();
            sources.push(GdtSource { full_path: full, relative_name: format!("source_data/f{i}.gdt") });
        }
        fs::write(dir.path().join("f1.gdtx"), gdt(&["c"])).unwrap();
        let guard = WriteGuard::from_system();
        let entries: Vec<Entry> = sources.iter().map(|s| crate::sources::load_entry(s, enc(), &guard).0).collect();
        let written = ticks(SystemTime::now() + age);
        let snapshot = Snapshot { root: dir.path().to_path_buf(), encoding: enc().name().to_owned(), written, entries };
        (dir, sources, snapshot)
    }

    fn names(entries: &[Entry]) -> Vec<Vec<String>> {
        entries.iter().map(|e| e.load.assets.iter().map(|a| a.name.clone()).collect()).collect()
    }

    const LATER: Duration = Duration::from_secs(60);

    #[test]
    fn a_snapshot_reads_back_as_it_was_written() {
        let (dir, _, snapshot) = install(LATER);
        let bytes = snapshot.encode(enc()).unwrap();
        let back = Snapshot::decode(&bytes).unwrap();
        assert_eq!(back.root, snapshot.root);
        assert_eq!(back.written, snapshot.written);
        assert_eq!(back.entries.len(), 3);
        for (a, b) in back.entries.iter().zip(&snapshot.entries) {
            assert_eq!((a.mark, a.sidecar_mark), (b.mark, b.sidecar_mark));
            assert_eq!((&a.load.name, &a.load.path, a.load.stamp), (&b.load.name, &b.load.path, b.load.stamp));
            assert_eq!(a.load.assets, b.load.assets);
            assert_eq!(a.load.sidecar.as_ref().map(|x| (&x.path, x.stamp, &x.assets)), b.load.sidecar.as_ref().map(|x| (&x.path, x.stamp, &x.assets)));
        }
        assert!(back.entries[1].load.sidecar.is_some() && back.entries[1].sidecar_mark.is_some());
        // Through the file, for the install and code page it was made for only.
        let file = file_for(dir.path(), dir.path(), enc());
        write(&file, &bytes).unwrap();
        assert!(read(&file, dir.path(), enc()).is_some());
        assert!(read(&file, &dir.path().join("other"), enc()).is_none());
        assert!(read(&file, dir.path(), GdtEncoding::for_code_page(1251)).is_none());
    }

    #[test]
    fn a_damaged_or_cut_snapshot_is_none() {
        let (_dir, _, snapshot) = install(LATER);
        let bytes = snapshot.encode(enc()).unwrap();
        assert!(Snapshot::decode(&bytes[..bytes.len() - 1]).is_none());
        assert!(Snapshot::decode(&[]).is_none());
        for at in [0, 9, bytes.len() / 2, bytes.len() - 1] {
            let mut bad = bytes.clone();
            bad[at] ^= 0x40;
            assert!(Snapshot::decode(&bad).is_none(), "a flipped bit at {at}");
        }
    }

    #[test]
    fn unchanged_files_are_kept_without_being_read() {
        let (_dir, _, snapshot) = install(LATER);
        let before = names(&snapshot.entries);
        let checked = check(snapshot, enc(), &WriteGuard::from_system());
        assert_eq!((checked.reread, checked.dropped), (0, 0));
        assert_eq!(names(&checked.entries), before);
    }

    #[test]
    fn a_changed_file_is_read_again_and_a_deleted_one_is_left_out() {
        let (_dir, sources, snapshot) = install(LATER);
        fs::write(&sources[0].full_path, gdt(&["a", "b", "new"])).unwrap();
        fs::remove_file(&sources[2].full_path).unwrap();
        let checked = check(snapshot, enc(), &WriteGuard::from_system());
        assert_eq!((checked.reread, checked.dropped), (1, 1));
        assert_eq!(names(&checked.entries), [vec!["a", "b", "new"], vec!["c"]]);
        // What was read again is what a load reads: the new bytes' stamp and ranges.
        let now = fs::read(&sources[0].full_path).unwrap();
        assert_eq!(checked.entries[0].load.stamp, Some(Stamp::of(&now)));
        assert_eq!(checked.entries[0].load.assets, ap_gdt::index::index(&now, enc()));
    }

    #[test]
    fn a_same_length_rewrite_is_seen_by_its_time() {
        let (_dir, sources, snapshot) = install(LATER);
        let old = snapshot.entries[1].mark.unwrap();
        fs::write(&sources[1].full_path, gdt(&["z"])).unwrap();
        let file = fs::OpenOptions::new().write(true).open(&sources[1].full_path).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_nanos(old.modified * 100) + Duration::from_secs(5)).unwrap();
        drop(file);
        assert_eq!(Mark::of(&sources[1].full_path).unwrap().len, old.len, "the test's rewrite keeps the length");
        let checked = check(snapshot, enc(), &WriteGuard::from_system());
        assert_eq!(checked.reread, 1);
        assert_eq!(names(&checked.entries)[1], ["z"]);
    }

    #[test]
    fn a_gdtx_that_came_went_or_changed_has_its_gdt_read_again() {
        let guard = WriteGuard::from_system();
        // Came.
        let (dir, _, snapshot) = install(LATER);
        fs::write(dir.path().join("f0.gdtx"), gdt(&["a"])).unwrap();
        let checked = check(snapshot, enc(), &guard);
        assert_eq!(checked.reread, 1);
        assert!(checked.entries[0].load.sidecar.is_some() && checked.entries[0].sidecar_mark.is_some());
        // Went.
        let (dir, _, snapshot) = install(LATER);
        fs::remove_file(dir.path().join("f1.gdtx")).unwrap();
        let checked = check(snapshot, enc(), &guard);
        assert_eq!(checked.reread, 1);
        assert!(checked.entries[1].load.sidecar.is_none() && checked.entries[1].sidecar_mark.is_none());
        // Changed.
        let (dir, _, snapshot) = install(LATER);
        fs::write(dir.path().join("f1.gdtx"), gdt(&["c", "c2"])).unwrap();
        let checked = check(snapshot, enc(), &guard);
        assert_eq!(checked.reread, 1);
        assert_eq!(checked.entries[1].load.sidecar.as_ref().unwrap().assets.len(), 2);
    }

    #[test]
    fn a_file_written_as_the_snapshot_was_made_is_read_again() {
        // The snapshot's time is now: every file's last write is inside the window where a time can't tell.
        let (_dir, _, snapshot) = install(Duration::ZERO);
        let checked = check(snapshot, enc(), &WriteGuard::from_system());
        assert_eq!((checked.reread, checked.dropped), (3, 0));
    }

    #[test]
    fn a_launch_gives_what_a_full_load_gives_and_says_what_to_write() {
        let guard = WriteGuard::from_system();
        let (dir, sources, snapshot) = install(LATER);
        let file = file_for(dir.path(), dir.path(), enc());
        assert!(launch(&file, dir.path(), enc(), &guard, SystemTime::now()).is_none(), "no snapshot yet");
        write(&file, &snapshot.encode(enc()).unwrap()).unwrap();
        // Nothing changed: the snapshot's loads, and nothing to write.
        let same = launch(&file, dir.path(), enc(), &guard, SystemTime::now()).unwrap();
        assert!(same.rewrite.is_none() && same.reread == 0 && same.dropped == 0);
        assert_eq!(same.paths, sources.iter().map(|s| s.full_path.clone()).collect::<Vec<_>>());
        // A file changed and one went: what a load of what is there now gives, and the snapshot to keep.
        fs::write(&sources[0].full_path, gdt(&["only"])).unwrap();
        fs::remove_file(&sources[1].full_path).unwrap();
        let changed = launch(&file, dir.path(), enc(), &guard, SystemTime::now() + LATER).unwrap();
        assert_eq!((changed.reread, changed.dropped), (1, 1));
        let full: Vec<GdtLoad> =
            [&sources[0], &sources[2]].iter().map(|s| crate::sources::load_entry(s, enc(), &guard).0.load).collect();
        assert_eq!(changed.loads.len(), 2);
        for (a, b) in changed.loads.iter().zip(&full) {
            assert_eq!((&a.name, &a.path, a.stamp, &a.assets), (&b.name, &b.path, b.stamp, &b.assets));
        }
        // Written, the next launch finds nothing to do.
        write(&file, &changed.rewrite.unwrap()).unwrap();
        let next = launch(&file, dir.path(), enc(), &guard, SystemTime::now()).unwrap();
        assert!(next.rewrite.is_none() && next.reread == 0 && next.dropped == 0);
        assert_eq!(next.loads.len(), 2);
    }

    #[test]
    fn a_full_load_collects_the_snapshot_a_launch_then_reads() {
        let guard = WriteGuard::from_system();
        let (dir, sources, _) = install(LATER);
        let mut collector = Collector::default();
        let mut loads = Vec::new();
        crate::sources::load_wave(&sources, enc(), &guard, crate::sources::DrainTiming::default(), &mut |b| {
            collector.add(&b.loads, &b.marks);
            loads.extend(b.loads);
        });
        let began = SystemTime::now() + LATER;
        let file = file_for(dir.path(), dir.path(), enc());
        write(&file, &collector.finish(dir.path(), enc(), began).unwrap()).unwrap();
        let back = launch(&file, dir.path(), enc(), &guard, SystemTime::now()).unwrap();
        assert!(back.rewrite.is_none());
        assert_eq!(back.loads.len(), loads.len());
        for (a, b) in back.loads.iter().zip(&loads) {
            assert_eq!((&a.name, &a.path, a.stamp, &a.assets), (&b.name, &b.path, b.stamp, &b.assets));
            assert_eq!(a.sidecar.as_ref().map(|x| (&x.path, x.stamp, &x.assets)), b.sidecar.as_ref().map(|x| (&x.path, x.stamp, &x.assets)));
        }
    }

    #[test]
    fn gdts_the_snapshot_does_not_have_are_named_in_catalog_order() {
        let at = |n: &str| GdtSource { full_path: PathBuf::from(format!(r"C:\bo3\{n}")), relative_name: n.to_owned() };
        let catalog = [at("a.gdt"), at("b.gdt"), at("c.gdt")];
        let have = |names: &[&str]| names.iter().map(|n| PathBuf::from(format!(r"c:\BO3\{n}"))).collect::<Vec<_>>();
        let (missing, same) = missing_from(&catalog, &have(&["a.gdt", "b.gdt", "c.gdt"]));
        assert!(missing.is_empty() && same, "paths compare ignoring case");
        let (missing, same) = missing_from(&catalog, &have(&["c.gdt"]));
        assert_eq!(missing.iter().map(|s| s.relative_name.as_str()).collect::<Vec<_>>(), ["a.gdt", "b.gdt"]);
        assert!(!same);
        let (missing, same) = missing_from(&catalog, &have(&["b.gdt", "a.gdt", "c.gdt"]));
        assert!(missing.is_empty() && !same, "the same files in another order");
    }
}
