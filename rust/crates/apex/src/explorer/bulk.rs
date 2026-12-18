//! Turn an extension on or off for many assets at once (AP-BRW-45): "Turn on <title> for N assets" in the palette, over
//! the asset list's selection. Parents are switched first, an asset that would read the
//! wanted value from its parent follows it, and the whole switch is one placement step that Ctrl+Z takes back.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ap_ext::Manifest;
use ap_model::history::BatchId;
use ap_model::record::RecordId;
use titanium::prelude::*;

use crate::clock;
use crate::commands::Command;
use crate::workbench::Workbench;

/// Batch ids of bulk switches: far above the ids an editor's own edits use, so the two never meet.
static NEXT_BATCH: AtomicU64 = AtomicU64::new(1 << 40);

/// A fresh batch id.
fn new_batch() -> BatchId {
    BatchId(NEXT_BATCH.fetch_add(1, Ordering::Relaxed))
}

/// One palette item: switch `manifest` on or off for `count` assets of the selection.
#[derive(Clone, Debug)]
pub struct Offer {
    pub manifest: Arc<Manifest>,
    pub on: bool,
    pub count: usize,
}

impl Offer {
    /// "Turn on Weapon tech for 3 assets".
    pub fn label(&self) -> String {
        label(self.manifest.display_title(), self.on, self.count)
    }
}

pub fn label(title: &str, on: bool, count: usize) -> String {
    format!(
        "Turn {} {} for {} asset{}",
        if on { "on" } else { "off" },
        title,
        ap_model::query::group_thousands(count),
        if count == 1 { "" } else { "s" }
    )
}

impl Workbench {
    /// The assets a bulk switch acts on: the asset list's selection.
    fn bulk_selection(&self, cx: &App) -> Vec<RecordId> {
        self.explorer.read(cx).selected_assets(cx)
    }

    /// The switches the palette offers now: for each extension with an `enabledBy` key, on and off, where they would
    /// change at least one selected asset.
    pub(crate) fn bulk_offers(&self, cx: &App) -> Vec<Offer> {
        let Some(doc) = self.document.as_ref().map(|d| d.read(cx)) else { return Vec::new() };
        let selection = self.bulk_selection(cx);
        if selection.is_empty() {
            return Vec::new();
        }
        let schemas: HashMap<RecordId, _> = selection.iter().map(|&id| (id, doc.extension_schemas_of(id))).collect();
        let of = |id: RecordId| schemas.get(&id).cloned().unwrap_or_default();
        let mut out = Vec::new();
        for manifest in doc.extensions.manifests().iter().filter(|m| m.enabled_by.is_some()) {
            for on in [true, false] {
                let count = ap_ext::asset::switching(&doc.store, &selection, manifest, on, &of).len();
                if count > 0 {
                    out.push(Offer { manifest: manifest.clone(), on, count });
                }
            }
        }
        out
    }

    /// Runs the switch a palette item offered.
    pub(crate) fn run_bulk_switch(&mut self, manifest_id: &str, on: bool, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else { return };
        if self.placement_blocked(cx) {
            return;
        }
        let selection = self.bulk_selection(cx);
        let undo = Command::Undo.gesture_text();
        let batch = new_batch();
        let now = clock::now();
        let status = doc.update(cx, |d, cx| {
            let manifest = d.extensions.manifest(manifest_id).cloned()?;
            let schemas: HashMap<RecordId, _> = selection.iter().map(|&id| (id, d.extension_schemas_of(id))).collect();
            let of = |id: RecordId| schemas.get(&id).cloned().unwrap_or_default();
            let done = ap_ext::asset::set_on(&mut d.store, &selection, &manifest, on, &of, batch, now);
            let status = ap_ext::asset::set_on_status(&manifest, on, &done, &undo);
            let back = format!("Turned {} {}", if on { "off" } else { "on" }, manifest.display_title());
            d.store.record_switch(done.edited.clone(), batch, status.clone(), back, now);
            cx.notify();
            Some(status)
        });
        if let Some(status) = status {
            self.follow_store(cx);
            self.set_note(status.into(), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_brw_45_the_item_says_what_it_turns_and_for_how_many() {
        let m = "Weapon tech";
        assert_eq!(label(m, true, 3), "Turn on Weapon tech for 3 assets");
        assert_eq!(label(m, false, 1), "Turn off Weapon tech for 1 asset");
        assert_eq!(label(m, true, 1204), "Turn on Weapon tech for 1,204 assets");
    }
}
