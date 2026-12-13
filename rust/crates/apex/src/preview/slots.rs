//! A material's texture slots (C# `MaterialSlotViewModel` and `SyncSlots`, AP-PREV-14 to -16): one per image reference
//! that has a value, shading maps first; kept in place across reloads so an unchanged (key, image) keeps its thumbnail.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ap_render::preview::compose::CancelFlag;
use titanium::preview_parts::RenderImage;
use titanium::prelude::*;

/// APE's order for the maps that define the shading.
pub const SLOT_ORDER: [&str; 5] = ["colorMap", "normalMap", "specColorMap", "glossMap", "occlusionMap"];

/// 240 px of render, the dock header and insets, a one-line summary and one compact map row.
pub(super) const MATERIAL_HEIGHT: f32 = 360.;

/// Available height includes the dock header. In a short dock the subject menu stays available
/// and the strip yields to the render or an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Strip {
    Hidden,
    Compact,
    Full,
}

pub(super) fn strip(height: f32) -> Strip {
    if height >= 456. { Strip::Full } else if height >= 240. { Strip::Compact } else { Strip::Hidden }
}

pub struct Slot {
    pub key: String,
    pub label: String,
    /// The image asset's name.
    pub name: String,
    /// The image asset is loaded: the slot opens it.
    pub can_open: bool,
    pub status: String,
    pub thumb: Option<Arc<RenderImage>>,
    /// Set when the slot is dropped: its own load stops.
    pub cancel: CancelFlag,
    pub task: Option<Task<()>>,
}

impl Slot {
    fn new(key: &str, label: &str, name: &str) -> Slot {
        Slot {
            key: key.to_owned(),
            label: label.to_owned(),
            name: name.to_owned(),
            can_open: false,
            status: String::new(),
            thumb: None,
            cancel: Arc::new(AtomicBool::new(false)),
            task: None,
        }
    }

    /// The card's tooltip (AP-PREV-16).
    pub fn tip(&self) -> String {
        if self.can_open { format!("Open image asset {}", self.name) } else { format!("{} isn't in any loaded GDT", self.name) }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// `filled` (key, label, image) in slot order: the shading maps first, in APE's order, then the rest as the schema has them.
pub fn ordered(mut filled: Vec<(String, String, String)>) -> Vec<(String, String, String)> {
    let rank = |k: &str| SLOT_ORDER.iter().position(|s| s.eq_ignore_ascii_case(k)).unwrap_or(SLOT_ORDER.len());
    filled.sort_by_key(|(k, _, _)| rank(k));
    filled
}

/// Brings `slots` to `filled` in place; returns the indexes of new slots, whose thumbnails must load.
pub fn sync(slots: &mut Vec<Slot>, filled: &[(String, String, String)]) -> Vec<usize> {
    let mut kept: Vec<Slot> = std::mem::take(slots);
    let mut fresh = Vec::new();
    for (i, (key, label, name)) in filled.iter().enumerate() {
        match kept.iter().position(|s| s.key.eq_ignore_ascii_case(key) && s.name == *name) {
            Some(at) => slots.push(kept.remove(at)),
            None => {
                slots.push(Slot::new(key, label, name));
                fresh.push(i);
            }
        }
    }
    // What's left was dropped: its loads stop as it goes.
    drop(kept);
    fresh
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(k: &str, v: &str) -> (String, String, String) {
        (k.to_owned(), k.to_owned(), v.to_owned())
    }

    #[test]
    fn map_strip_yields_to_the_viewport_in_a_short_dock() {
        assert_eq!(strip(120.), Strip::Hidden);
        assert_eq!(strip(239.), Strip::Hidden);
        assert_eq!(strip(MATERIAL_HEIGHT), Strip::Compact);
        assert_eq!(strip(456.), Strip::Full);
    }

    #[test]
    fn ap_prev_14_shading_maps_come_first() {
        let o = ordered(vec![f("detailMap", "d"), f("normalMap", "n"), f("colorMap", "c"), f("customMap", "x")]);
        let keys: Vec<_> = o.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(keys, ["colorMap", "normalMap", "detailMap", "customMap"]);
    }

    #[test]
    fn ap_prev_15_unchanged_slots_keep_their_state_and_dropped_ones_cancel() {
        let mut slots = Vec::new();
        assert_eq!(sync(&mut slots, &[f("colorMap", "a"), f("normalMap", "b")]), vec![0, 1]);
        slots[0].status = "64×64".into();
        let dropped = slots[1].cancel.clone();
        let fresh = sync(&mut slots, &[f("colorMap", "a"), f("normalMap", "c")]);
        assert_eq!(fresh, vec![1], "only the changed reference loads");
        assert_eq!(slots[0].status, "64×64", "the kept slot keeps its thumbnail and status");
        assert!(dropped.load(Ordering::Relaxed), "the dropped slot's load stops");
        assert_eq!(slots[1].tip(), "c isn't in any loaded GDT");
        slots[1].can_open = true;
        assert_eq!(slots[1].tip(), "Open image asset c");
    }
}
