//! The corpus-wide reference scan as a job that owns what it needs, so the app can run it off the UI thread (C#
//! `FindReferencesAsync`). [`AssetStore::scan_references`] does the same on the calling thread; this splits it in two:
//! [`AssetStore::reference_job`] decides what memory can tell (parents, values already read) and lists the bodies
//! still to read, and [`ReferenceJob::run`] reads those without touching the store.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ap_gdt::edits::eq_ignore_case;
use ap_gdt::lex::PropertyReader;

use crate::record::{BodyRef, RecordId};
use crate::store::{AssetStore, BodySource};

enum Item {
    /// Decided from memory.
    Hit(RecordId),
    /// Its body is in a file and must be read.
    Body { id: RecordId, path: PathBuf, body: BodyRef },
}

/// A reference scan for one name, ready to run on any thread.
pub struct ReferenceJob {
    needle: Vec<u8>,
    source: Arc<dyn BodySource>,
    items: Vec<Item>,
}

impl AssetStore {
    /// Plans the scan [`AssetStore::scan_references`] runs: results are the same, in GDT order. A name the code page
    /// can't hold refers to nothing.
    pub fn reference_job(&self, name: &str, exclude: Option<RecordId>) -> ReferenceJob {
        let mut job = ReferenceJob { needle: Vec::new(), source: self.source.clone(), items: Vec::new() };
        let Ok(needle) = self.enc.encode(name) else { return job };
        job.needle = needle.into_owned();
        for (_, g) in self.gdts() {
            let path = g.path.as_deref();
            for &id in &g.assets {
                if Some(id) == exclude {
                    continue;
                }
                let rec = &self.records[id.index()];
                if rec.parent.as_deref().is_some_and(|p| eq_ignore_case(p, name)) {
                    job.items.push(Item::Hit(id));
                    continue;
                }
                match (rec.contents.values.get(), rec.contents.body, path) {
                    (Some(values), _, _) if values.iter().any(|(_, v)| eq_ignore_case(v, name)) => {
                        job.items.push(Item::Hit(id));
                    }
                    (Some(_), _, _) => {}
                    (None, Some(body), Some(path)) => job.items.push(Item::Body { id, path: path.to_path_buf(), body }),
                    _ => {}
                }
            }
        }
        job
    }
}

impl ReferenceJob {
    /// How many bodies the scan has to read (0: it was decided from memory).
    pub fn reads(&self) -> usize {
        self.items.iter().filter(|i| matches!(i, Item::Body { .. })).count()
    }

    /// Reads the bodies and returns every referrer in order; `None` when `cancel` was set along the way.
    pub fn run(&self, cancel: &AtomicBool) -> Option<Vec<RecordId>> {
        let mut out = Vec::new();
        for item in &self.items {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            match item {
                Item::Hit(id) => out.push(*id),
                Item::Body { id, path, body } => {
                    let Some(bytes) = self.source.read(path, body.start..body.start + body.len) else { continue };
                    if PropertyReader::new(&bytes).any(|(_, v)| {
                        v.len() == self.needle.len()
                            && v.iter()
                                .zip(&self.needle)
                                .all(|(&x, &y)| x == y || ((x | 0x20) == (y | 0x20) && (x | 0x20).is_ascii_lowercase()))
                    }) {
                        out.push(*id);
                    }
                }
            }
        }
        Some(out)
    }
}
