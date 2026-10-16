//! The disk behind the pure crates: GDT bodies for `ap-model`'s store, deffiles for `ap-gdf`, and loading an install's
//! GDTs (with their `.gdtx`) into the store's inputs.
//!
//! The store keeps no file bytes: it reads an asset's body range when the asset is first read and caches the values,
//! so an install's ~450 MB of GDTs isn't held in memory.

use std::borrow::Cow;
use std::fs::OpenOptions;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::ops::Range;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use ap_gdt::encoding::GdtEncoding;
use ap_gdt::index::index;
use ap_model::store::{BodySource, GdtLoad, SidecarLoad};

use crate::catalog::GdtSource;
use crate::guard::WriteGuard;
use crate::load::Unreadable;
use crate::stamp::GdtStamp;

/// Read sharing with everyone: never lock a GDT another tool has open.
const SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;

/// Bodies read from the files on disk, on demand.
#[derive(Clone, Copy, Debug, Default)]
pub struct DiskBodies;

impl BodySource for DiskBodies {
    fn read(&self, path: &Path, range: Range<usize>) -> Option<Cow<'_, [u8]>> {
        let mut file = OpenOptions::new().read(true).share_mode(SHARE_ALL).open(path).ok()?;
        let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
        let end = range.end.min(len);
        let start = range.start.min(end);
        file.seek(SeekFrom::Start(start as u64)).ok()?;
        let mut buf = vec![0; end - start];
        file.read_exact(&mut buf).ok()?;
        Some(Cow::Owned(buf))
    }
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
