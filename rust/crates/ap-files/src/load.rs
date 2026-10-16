//! Loading the install's GDTs for the asset model: read each file once and index it, side by side on all cores.
//! Values stay unparsed; the model materializes an asset's body from the bytes kept here when it's first read.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use ap_gdt::encoding::GdtEncoding;
use ap_gdt::index::{IndexedAsset, index};

use crate::catalog::GdtSource;
use crate::stamp::GdtStamp;

/// One GDT as read: its bytes (the model parses bodies from them lazily), what it held, and its assets.
pub struct LoadedGdt {
    pub path: PathBuf,
    /// Relative to the install root, with forward slashes (`source_data/zm_weapons.gdt`).
    pub name: String,
    pub bytes: Vec<u8>,
    pub stamp: GdtStamp,
    pub assets: Vec<IndexedAsset>,
}

/// A GDT that couldn't be read: it is listed but never written (AP-SAVE).
pub struct Unreadable {
    pub path: PathBuf,
    pub name: String,
    pub error: String,
}

/// Reads and indexes `sources` in the given order. `progress` is told each finished file's count, from any thread.
pub fn load_all(
    sources: &[GdtSource],
    enc: GdtEncoding,
    progress: &(dyn Fn(usize) + Sync),
) -> (Vec<LoadedGdt>, Vec<Unreadable>) {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().max(2));
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let mut slots: Vec<Option<Result<LoadedGdt, Unreadable>>> = Vec::new();
    slots.resize_with(sources.len(), || None);
    let results: Vec<Vec<(usize, Result<LoadedGdt, Unreadable>)>> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(source) = sources.get(i) else { break };
                        mine.push((i, load_one(source, enc)));
                        progress(done.fetch_add(1, Ordering::Relaxed) + 1);
                    }
                    mine
                })
            })
            .collect();
        workers.into_iter().filter_map(|w| w.join().ok()).collect()
    });
    for (i, r) in results.into_iter().flatten() {
        slots[i] = Some(r);
    }
    let mut loaded = Vec::with_capacity(sources.len());
    let mut unreadable = Vec::new();
    for slot in slots.into_iter().flatten() {
        match slot {
            Ok(gdt) => loaded.push(gdt),
            Err(bad) => unreadable.push(bad),
        }
    }
    (loaded, unreadable)
}

fn load_one(source: &GdtSource, enc: GdtEncoding) -> Result<LoadedGdt, Unreadable> {
    match GdtStamp::read(&source.full_path) {
        Ok((stamp, bytes)) => {
            let assets = index(&bytes, enc);
            Ok(LoadedGdt { path: source.full_path.clone(), name: source.relative_name.clone(), bytes, stamp, assets })
        }
        Err(e) => {
            Err(Unreadable { path: source.full_path.clone(), name: source.relative_name.clone(), error: e.to_string() })
        }
    }
}
