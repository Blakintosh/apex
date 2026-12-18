//! An owned copy of what a search reads of every asset, so a scan can run on another thread while the UI thread goes
//! on (AP-PAL-10). The store itself stays on the UI thread; this holds the names, the flags and, for each asset, either
//! the values already in memory or where its body is to be read from, so the disk read happens on the scanning thread.

use std::collections::HashSet;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Arc;

use ap_gdf::AssetSchema;
use ap_gdt::encoding::GdtEncoding;
use ap_gdt::layout::read_values;

use super::{AssetStore, BodySource};
use crate::query::AssetView;
use crate::record::{BodyRef, RecordId, Values};

enum ScanValues {
    /// The asset has no body to read (made this session with nothing, or its file is unknown).
    Empty,
    /// Held in memory: opened, edited or made this session.
    Memory(Values),
    /// Read from the GDT when the scan asks.
    Body { source: Arc<dyn BodySource>, path: Arc<Path>, enc: GdtEncoding, body: BodyRef },
}

/// One asset as a scan sees it. Owns everything it reads, so it can cross threads.
pub struct ScanAsset {
    pub id: RecordId,
    name: String,
    type_name: Arc<str>,
    gdt_name: Arc<str>,
    changed: bool,
    problems: bool,
    schema: Option<Arc<AssetSchema>>,
    values: ScanValues,
}

impl AssetView for ScanAsset {
    fn name(&self) -> &str {
        &self.name
    }

    fn type_name(&self) -> &str {
        &self.type_name
    }

    fn gdt_name(&self) -> &str {
        &self.gdt_name
    }

    fn props(&self, visit: &mut dyn FnMut(&str, &str) -> ControlFlow<()>) {
        match &self.values {
            ScanValues::Empty => {}
            ScanValues::Memory(values) => {
                for (k, v) in values.iter() {
                    if visit(k, v).is_break() {
                        return;
                    }
                }
            }
            ScanValues::Body { source, path, enc, body } => {
                let Some(bytes) = source.read(path, body.start..body.start + body.len) else { return };
                let values = read_values(&bytes, *enc);
                for (k, v) in values.iter() {
                    if visit(k, v).is_break() {
                        return;
                    }
                }
            }
        }
    }

    fn changed_this_session(&self) -> bool {
        self.changed
    }

    fn has_problems(&self) -> bool {
        self.problems
    }

    fn schema(&self) -> Option<&AssetSchema> {
        self.schema.as_deref()
    }
}

impl AssetStore {
    /// Every live asset as a [`ScanAsset`], grouped by GDT in load order (the scan's chunks are runs of these groups).
    /// `problems` is the set of assets with validation problems. Reads no asset bodies: that is left to the scan.
    #[must_use]
    pub fn scan_snapshot(&self, problems: &HashSet<RecordId>) -> Vec<Vec<ScanAsset>> {
        self.gdts()
            .map(|(_, gdt)| {
                let gdt_name: Arc<str> = Arc::from(gdt.name());
                let path: Option<Arc<Path>> = gdt.path.as_deref().map(Arc::from);
                gdt.assets
                    .iter()
                    .filter_map(|&id| {
                        let rec = &self.records[id.index()];
                        if !rec.live || rec.stock.is_some() {
                            return None;
                        }
                        let values = match (rec.contents.values.get(), rec.contents.body, &path) {
                            (Some(v), _, _) => ScanValues::Memory(v.clone()),
                            (None, Some(body), Some(path)) => {
                                ScanValues::Body { source: self.source.clone(), path: path.clone(), enc: self.enc, body }
                            }
                            _ => ScanValues::Empty,
                        };
                        Some(ScanAsset {
                            id,
                            name: rec.name.clone(),
                            type_name: rec.type_name.clone(),
                            gdt_name: gdt_name.clone(),
                            changed: rec.session_edits,
                            problems: problems.contains(&id),
                            schema: self.schemas.get(ap_gdt::edits::fold_key(&rec.type_name).as_ref()).cloned(),
                            values,
                        })
                    })
                    .collect()
            })
            .collect()
    }
}
