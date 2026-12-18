//! The disk behind the pure crates: GDT bodies for `ap-model`'s store, deffiles for `ap-gdf`, and loading an install's
//! GDTs (with their `.gdtx`) into the store's inputs.
//!
//! The store keeps no file bytes: it reads an asset's body range when the asset is first read and caches the values,
//! so an install's ~450 MB of GDTs isn't held in memory.

use std::borrow::Cow;
use std::fs::OpenOptions;
use std::io::Read as _;
use std::ops::Range;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ap_gdt::encoding::GdtEncoding;
use ap_gdt::index::index;
use ap_model::store::{BodySource, GdtLoad, SidecarLoad};

use crate::catalog::GdtSource;
use crate::guard::WriteGuard;
use crate::load::Unreadable;
use crate::stamp::GdtStamp;

/// Read sharing with everyone: never lock a GDT another tool has open.
const SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;

/// Bodies read from the files on disk, on demand. The last few files read are kept whole: records sit in file order,
/// so a scan over every asset (a `prop:` search) reads each GDT once rather than opening it per asset.
#[derive(Default)]
pub struct DiskBodies {
    recent: Mutex<Vec<(PathBuf, Arc<[u8]>)>>,
}

/// How many whole files `DiskBodies` keeps.
const RECENT_FILES: usize = 8;

impl DiskBodies {
    /// Forgets a file's bytes (it changed on disk).
    pub fn invalidate(&self, path: &Path) {
        if let Ok(mut recent) = self.recent.lock() {
            recent.retain(|(p, _)| p != path);
        }
    }

    fn file(&self, path: &Path) -> Option<Arc<[u8]>> {
        if let Ok(mut recent) = self.recent.lock()
            && let Some(i) = recent.iter().position(|(p, _)| p == path)
        {
            let hit = recent.remove(i);
            let bytes = hit.1.clone();
            recent.push(hit);
            return Some(bytes);
        }
        let mut file = OpenOptions::new().read(true).share_mode(SHARE_ALL).open(path).ok()?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).ok()?;
        let bytes: Arc<[u8]> = bytes.into();
        if let Ok(mut recent) = self.recent.lock() {
            if recent.len() >= RECENT_FILES {
                recent.remove(0);
            }
            recent.push((path.to_path_buf(), bytes.clone()));
        }
        Some(bytes)
    }
}

impl BodySource for DiskBodies {
    fn read(&self, path: &Path, range: Range<usize>) -> Option<Cow<'_, [u8]>> {
        let bytes = self.file(path)?;
        let end = range.end.min(bytes.len());
        let start = range.start.min(end);
        Some(Cow::Owned(bytes[start..end].to_vec()))
    }
}

/// A `.gdt` or `.gdtx` read again for a reload (the watcher's batch, a conflict being resolved, a restored backup).
#[derive(Clone, Debug)]
pub struct Reindexed {
    pub path: PathBuf,
    pub stamp: GdtStamp,
    pub assets: Vec<ap_gdt::index::IndexedAsset>,
}

/// Reads and indexes one file, never locking it.
///
/// # Errors
/// The file is gone (`NotFound`) or can't be read yet (another program is still writing it).
pub fn reindex(path: &Path, enc: GdtEncoding) -> std::io::Result<Reindexed> {
    let (stamp, bytes) = GdtStamp::read(path)?;
    Ok(Reindexed { path: path.to_path_buf(), stamp, assets: index(&bytes, enc) })
}

/// When each file was last written, as the load saw it (the `last_write` of the stamps a save expects, which C# kept
/// for its messages). Files that can't be read are left out.
pub fn last_writes(paths: &[PathBuf]) -> Vec<(PathBuf, std::time::SystemTime)> {
    paths
        .iter()
        .filter_map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok().map(|t| (p.clone(), t)))
        .collect()
}

/// The install's `deffiles` folder, for `ap_gdf::load_all`.
pub struct DeffileDir(pub PathBuf);

impl ap_gdf::Source for DeffileDir {
    fn read(&self, relative: &str) -> Option<Vec<u8>> {
        std::fs::read(self.0.join(relative)).ok()
    }

    fn files(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(&self.0) else { return Vec::new() };
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort_by_key(|n| n.to_ascii_lowercase());
        names
    }
}

/// Reads and indexes `sources` (and each GDT's `.gdtx`) for the store, on all cores, in catalog order. `progress` is
/// told each finished file's count. A `.gdtx` left moved aside by an interrupted removal is put back first.
pub fn load_for_store(
    sources: &[GdtSource],
    enc: GdtEncoding,
    guard: &WriteGuard,
    progress: &(dyn Fn(usize) + Sync),
) -> (Vec<GdtLoad>, Vec<Unreadable>) {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().max(2));
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let mut slots: Vec<Option<GdtLoad>> = Vec::new();
    slots.resize_with(sources.len(), || None);
    let mut unreadable = Vec::new();
    let results: Vec<Vec<(usize, GdtLoad, Option<Unreadable>)>> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(source) = sources.get(i) else { break };
                        let (load, bad) = load_one(source, enc, guard);
                        mine.push((i, load, bad));
                        progress(done.fetch_add(1, Ordering::Relaxed) + 1);
                    }
                    mine
                })
            })
            .collect();
        workers.into_iter().filter_map(|w| w.join().ok()).collect()
    });
    for (i, load, bad) in results.into_iter().flatten() {
        slots[i] = Some(load);
        unreadable.extend(bad);
    }
    (slots.into_iter().flatten().collect(), unreadable)
}

/// The catalog split into the two load waves (AP-DATA-32): `source_data/...` first, then everything else (the
/// `xanim_export` and `model_export` sidecars, textures, maps and mods). Catalog order is kept inside each.
pub fn split_waves(sources: Vec<GdtSource>) -> (Vec<GdtSource>, Vec<GdtSource>) {
    sources.into_iter().partition(|s| s.relative_name.get(..12).is_some_and(|p| p.eq_ignore_ascii_case("source_data/")))
}

/// One drain of a wave: files in catalog order, `done` of `total` read so far.
pub struct WaveBatch {
    pub loads: Vec<GdtLoad>,
    /// Each load's file marks as read (the GDT's, its `.gdtx`'s), for the snapshot of the install.
    pub marks: Vec<(Option<crate::snapshot::Mark>, Option<crate::snapshot::Mark>)>,
    pub unreadable: Vec<Unreadable>,
    pub done: usize,
    pub total: usize,
}

/// How often and how much a wave is handed on while it is read (C# `IndexWaveAsync`: 120 ms, 200 files).
#[derive(Clone, Copy, Debug)]
pub struct DrainTiming {
    pub every: std::time::Duration,
    pub max_files: usize,
}

impl Default for DrainTiming {
    fn default() -> Self {
        DrainTiming { every: std::time::Duration::from_millis(120), max_files: 200 }
    }
}

type Ready = std::collections::BTreeMap<usize, (crate::snapshot::Entry, Option<Unreadable>)>;

/// Reads one wave on all cores while the calling thread hands finished files to `emit` every `timing.every`, at most
/// `timing.max_files` at a time, then the tail all at once (AP-DATA-32). Files reach `emit` in catalog order, so the
/// first asset of a name is the same as in a serial load. A file that fails (or panics) while being read becomes an
/// empty GDT. Does nothing for an empty wave.
pub fn load_wave(
    sources: &[GdtSource],
    enc: GdtEncoding,
    guard: &WriteGuard,
    timing: DrainTiming,
    emit: &mut dyn FnMut(WaveBatch),
) {
    let total = sources.len();
    if total == 0 {
        return;
    }
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().max(2)).min(total);
    let next = AtomicUsize::new(0);
    let (tx, rx) = std::sync::mpsc::channel::<(usize, crate::snapshot::Entry, Option<Unreadable>)>();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let tx = tx.clone();
            let next = &next;
            scope.spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(source) = sources.get(i) else { break };
                    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load_entry(source, enc, guard)));
                    let (load, bad) = read.unwrap_or_else(|_| {
                        let empty = crate::snapshot::Entry {
                            load: GdtLoad {
                                name: source.relative_name.clone(),
                                path: Some(source.full_path.clone()),
                                ..GdtLoad::default()
                            },
                            mark: None,
                            sidecar_mark: None,
                        };
                        let bad = Unreadable {
                            path: source.full_path.clone(),
                            name: source.relative_name.clone(),
                            error: "indexing failed".into(),
                        };
                        (empty, Some(bad))
                    });
                    if tx.send((i, load, bad)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let mut ready = Ready::new();
        let (mut received, mut handed) = (0usize, 0usize);
        let mut drain = |ready: &mut Ready, handed: &mut usize, done: usize, limit: usize| {
            let mut batch = WaveBatch { loads: Vec::new(), marks: Vec::new(), unreadable: Vec::new(), done, total };
            while batch.loads.len() < limit
                && let Some((entry, bad)) = ready.remove(handed)
            {
                batch.marks.push((entry.mark, entry.sidecar_mark));
                batch.loads.push(entry.load);
                batch.unreadable.extend(bad);
                *handed += 1;
            }
            if !batch.loads.is_empty() {
                emit(batch);
            }
        };
        let mut last = std::time::Instant::now();
        while received < total {
            let wait = timing.every.saturating_sub(last.elapsed());
            match rx.recv_timeout(wait) {
                Ok((i, load, bad)) => {
                    ready.insert(i, (load, bad));
                    received += 1;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if last.elapsed() >= timing.every {
                drain(&mut ready, &mut handed, received, timing.max_files);
                last = std::time::Instant::now();
            }
        }
        // The tail: everything still waiting, in one go.
        drain(&mut ready, &mut handed, total, usize::MAX);
    });
}

/// Reads and indexes `paths` in parallel, without locking any (AP-DATA-31). Results are in `paths` order.
pub fn reindex_many(paths: &[PathBuf], enc: GdtEncoding) -> Vec<std::io::Result<Reindexed>> {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().max(2)).min(paths.len());
    if threads <= 1 {
        return paths.iter().map(|p| reindex(p, enc)).collect();
    }
    let next = AtomicUsize::new(0);
    let slots: Mutex<Vec<Option<std::io::Result<Reindexed>>>> = Mutex::new((0..paths.len()).map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = paths.get(i) else { break };
                    let r = reindex(path, enc);
                    if let Ok(mut s) = slots.lock() {
                        s[i] = Some(r);
                    }
                }
            });
        }
    });
    let slots = slots.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    slots
        .into_iter()
        .zip(paths)
        .map(|(r, p)| r.unwrap_or_else(|| Err(std::io::Error::other(format!("not read: {}", p.display())))))
        .collect()
}

fn load_one(source: &GdtSource, enc: GdtEncoding, guard: &WriteGuard) -> (GdtLoad, Option<Unreadable>) {
    let (entry, bad) = load_entry(source, enc, guard);
    (entry.load, bad)
}

/// Reads and indexes one GDT and its `.gdtx`, with each file's length and last-write time as read (what the
/// snapshot of the install keeps, `crate::snapshot`).
pub fn load_entry(source: &GdtSource, enc: GdtEncoding, guard: &WriteGuard) -> (crate::snapshot::Entry, Option<Unreadable>) {
    use crate::snapshot::{Entry, Mark};
    let mark = |stamp: &GdtStamp| Mark::new(stamp.content.length, stamp.last_write);
    let sidecar_path = ap_model::sidecar::path_for(&source.full_path);
    let recovered = crate::save::recover_removed_sidecar(&sidecar_path, guard);
    let mut sidecar_mark = None;
    let sidecar = GdtStamp::read(&sidecar_path).ok().map(|(stamp, bytes)| {
        sidecar_mark = Some(mark(&stamp));
        SidecarLoad { path: sidecar_path.clone(), stamp: Some(stamp.content), assets: index(&bytes, enc), recovered }
    });
    match GdtStamp::read(&source.full_path) {
        Ok((stamp, bytes)) => (
            Entry {
                load: GdtLoad {
                    name: source.relative_name.clone(),
                    path: Some(source.full_path.clone()),
                    stamp: Some(stamp.content),
                    assets: index(&bytes, enc),
                    sidecar,
                },
                mark: Some(mark(&stamp)),
                sidecar_mark,
            },
            None,
        ),
        Err(e) => (
            Entry {
                load: GdtLoad {
                    name: source.relative_name.clone(),
                    path: Some(source.full_path.clone()),
                    stamp: None,
                    assets: Vec::new(),
                    sidecar,
                },
                mark: None,
                sidecar_mark,
            },
            Some(Unreadable { path: source.full_path.clone(), name: source.relative_name.clone(), error: e.to_string() }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn file_with(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, bytes).unwrap();
        p
    }

    fn slice(bodies: &DiskBodies, path: &Path, range: Range<usize>) -> Option<Vec<u8>> {
        bodies.read(path, range).map(|c| c.into_owned())
    }

    #[test]
    fn ap_data_10_bodies_are_read_lazily_and_re_read_after_invalidate() {
        let dir = tempfile::tempdir().unwrap();
        let p = file_with(dir.path(), "a.gdt", b"first");
        let bodies = DiskBodies::default();
        assert_eq!(slice(&bodies, &p, 1..3), Some(b"ir".to_vec()));
        // The whole file is kept: a rewrite is not seen until the file is forgotten.
        fs::write(&p, b"second!").unwrap();
        assert_eq!(slice(&bodies, &p, 0..100), Some(b"first".to_vec()));
        bodies.invalidate(&p);
        assert_eq!(slice(&bodies, &p, 0..100), Some(b"second!".to_vec()));
        // A range past the end is clamped; one that starts past the end is empty.
        assert_eq!(slice(&bodies, &p, 4..99), Some(b"nd!".to_vec()));
        assert_eq!(slice(&bodies, &p, 40..50), Some(Vec::new()));
        assert_eq!(slice(&bodies, &dir.path().join("missing.gdt"), 0..4), None);
    }

    #[test]
    fn ap_data_10_the_last_eight_whole_files_are_kept_and_the_least_recent_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let files: Vec<PathBuf> =
            (0..9).map(|i| file_with(dir.path(), &format!("f{i}.gdt"), format!("body{i}").as_bytes())).collect();
        let bodies = DiskBodies::default();
        for f in &files[..8] {
            assert!(slice(&bodies, f, 0..99).is_some());
        }
        // f0 is read from its buffer (the disk copy goes), which makes it the most recent.
        fs::remove_file(&files[0]).unwrap();
        assert_eq!(slice(&bodies, &files[0], 0..99), Some(b"body0".to_vec()));
        // A ninth file pushes out the least recent, f1.
        assert!(slice(&bodies, &files[8], 0..99).is_some());
        fs::remove_file(&files[1]).unwrap();
        assert_eq!(slice(&bodies, &files[1], 0..99), None, "f1 was dropped and is gone from disk");
        assert_eq!(slice(&bodies, &files[2], 0..99), Some(b"body2".to_vec()), "f2 is still buffered");
        assert_eq!(slice(&bodies, &files[0], 0..99), Some(b"body0".to_vec()));
    }

    fn catalog(dir: &Path, n: usize) -> Vec<GdtSource> {
        (0..n)
            .map(|i| {
                let full = dir.join(format!("f{i:03}.gdt"));
                fs::write(&full, format!("{{\r\n\t\"a{i}\" ( \"x.gdf\" )\r\n\t{{\r\n\t}}\r\n}}\r\n")).unwrap();
                GdtSource { full_path: full, relative_name: format!("source_data/f{i:03}.gdt") }
            })
            .collect()
    }

    fn collect(sources: &[GdtSource], timing: DrainTiming) -> Vec<WaveBatch> {
        let guard = WriteGuard::from_system();
        let mut got = Vec::new();
        load_wave(sources, GdtEncoding::for_code_page(1252), &guard, timing, &mut |b| got.push(b));
        got
    }

    #[test]
    fn ap_data_32_a_wave_is_handed_on_in_catalog_order_at_most_200_at_a_time_then_the_tail() {
        let dir = tempfile::tempdir().unwrap();
        let sources = catalog(dir.path(), 450);
        // A long interval: nothing is handed on until the tail, which takes everything left in one go.
        let tail_only = collect(&sources, DrainTiming { every: std::time::Duration::from_secs(60), max_files: 200 });
        assert_eq!(tail_only.len(), 1);
        assert_eq!(tail_only[0].loads.len(), 450);
        assert_eq!((tail_only[0].done, tail_only[0].total), (450, 450));
        // A short one: no drain is larger than the cap except the tail, and the files arrive in order.
        let cap = 7;
        let batches = collect(&sources, DrainTiming { every: std::time::Duration::from_millis(1), max_files: cap });
        let names: Vec<&str> = batches.iter().flat_map(|b| b.loads.iter().map(|l| l.name.as_str())).collect();
        let want: Vec<&str> = sources.iter().map(|s| s.relative_name.as_str()).collect();
        assert_eq!(names, want, "catalog order, each file once");
        let (last, drains) = batches.split_last().unwrap();
        assert!(drains.iter().all(|b| b.loads.len() <= cap), "drains are capped");
        assert_eq!(last.done, 450);
        assert!(batches.windows(2).all(|w| w[0].done <= w[1].done), "progress only grows");
    }

    #[test]
    fn ap_data_32_a_file_that_cannot_be_read_becomes_an_empty_gdt_and_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let mut sources = catalog(dir.path(), 3);
        sources[1].full_path = dir.path().join("gone.gdt");
        let batches = collect(&sources, DrainTiming::default());
        let loads: Vec<&GdtLoad> = batches.iter().flat_map(|b| b.loads.iter()).collect();
        assert_eq!(loads.len(), 3);
        assert!(loads[1].assets.is_empty() && loads[1].stamp.is_none());
        assert_eq!(loads[0].assets.len(), 1);
        let bad: Vec<&Unreadable> = batches.iter().flat_map(|b| b.unreadable.iter()).collect();
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].name, "source_data/f001.gdt");
        assert!(collect(&[], DrainTiming::default()).is_empty());
    }

    #[test]
    fn ap_data_32_source_data_is_the_first_wave_and_the_rest_follow_in_order() {
        let at = |n: &str| GdtSource { full_path: PathBuf::from(n), relative_name: n.to_owned() };
        let (first, rest) = split_waves(vec![
            at("source_data/a.gdt"),
            at("source_data/z/b.gdt"),
            at("texture_assets/t.gdt"),
            at("SOURCE_DATA/c.gdt"),
            at("model_export/m.gdt"),
        ]);
        let names = |v: &[GdtSource]| v.iter().map(|s| s.relative_name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&first), ["source_data/a.gdt", "source_data/z/b.gdt", "SOURCE_DATA/c.gdt"]);
        assert_eq!(names(&rest), ["texture_assets/t.gdt", "model_export/m.gdt"]);
    }

    #[test]
    fn ap_data_31_many_files_are_re_indexed_together_in_the_order_asked_and_a_missing_one_fails_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths: Vec<PathBuf> = catalog(dir.path(), 40).into_iter().map(|s| s.full_path).collect();
        paths.insert(5, dir.path().join("missing.gdt"));
        let got = reindex_many(&paths, GdtEncoding::for_code_page(1252));
        assert_eq!(got.len(), 41);
        assert_eq!(got[5].as_ref().unwrap_err().kind(), std::io::ErrorKind::NotFound);
        for (path, r) in paths.iter().zip(&got).filter(|(p, _)| !p.ends_with("missing.gdt")) {
            let r = r.as_ref().unwrap();
            assert_eq!(&r.path, path);
            assert_eq!(r.assets.len(), 1);
        }
        assert!(reindex_many(&[], GdtEncoding::for_code_page(1252)).is_empty());
    }

    #[test]
    fn ap_data_10_a_file_another_handle_holds_open_still_reads() {
        const SHARE_EVERYTHING: u32 = 0x7;
        let dir = tempfile::tempdir().unwrap();
        let p = file_with(dir.path(), "held.gdt", b"held body");
        // A tool that has the GDT open for read and write, sharing everything (how APE and Radiant hold them).
        let mut holder = OpenOptions::new().read(true).write(true).share_mode(SHARE_EVERYTHING).open(&p).unwrap();
        let bodies = DiskBodies::default();
        assert_eq!(slice(&bodies, &p, 0..99), Some(b"held body".to_vec()));
        // The read locked nothing: the holder can still write.
        std::io::Write::write_all(&mut holder, b"HELD").unwrap();
        bodies.invalidate(&p);
        assert_eq!(slice(&bodies, &p, 0..4), Some(b"HELD".to_vec()));
    }
}
