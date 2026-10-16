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

fn load_one(source: &GdtSource, enc: GdtEncoding, guard: &WriteGuard) -> (GdtLoad, Option<Unreadable>) {
    let sidecar_path = ap_model::sidecar::path_for(&source.full_path);
    let recovered = crate::save::recover_removed_sidecar(&sidecar_path, guard);
    let sidecar = GdtStamp::read(&sidecar_path).ok().map(|(stamp, bytes)| SidecarLoad {
        path: sidecar_path.clone(),
        stamp: Some(stamp.content),
        assets: index(&bytes, enc),
        recovered,
    });
    match GdtStamp::read(&source.full_path) {
        Ok((stamp, bytes)) => (
            GdtLoad {
                name: source.relative_name.clone(),
                path: Some(source.full_path.clone()),
                stamp: Some(stamp.content),
                assets: index(&bytes, enc),
                sidecar,
            },
            None,
        ),
        Err(e) => (
            GdtLoad { name: source.relative_name.clone(), path: Some(source.full_path.clone()), stamp: None, assets: Vec::new(), sidecar },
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
