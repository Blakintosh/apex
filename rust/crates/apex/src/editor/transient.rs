//! The editor's two short-lived marks: the arrival flash on the row a jump landed on (Go to property, a section picked
//! in the rail; `deck::first_row_of` says which row that is), and the confirmation in the header after a copy ("Copied"). Neither takes or gives room: the flash is a
//! layer behind the row, and the confirmation sits in the header's growing space.
//!
//! The flash is the kit's (`PropertyRow::flash`): each jump takes a new pulse, the row plays it once and times its own
//! fade. The confirmation is timed from the app's clock (`clock.rs`) and cleared by a timer, the way the status bar's
//! note is (`Workbench::set_note`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ap_model::record::Timestamp;
use titanium::prelude::*;

use super::AssetEditor;
use crate::clock;

/// How long the header's confirmation stays after a copy, in ms.
pub(super) const CONFIRM_MS: u64 = 1200;
/// The header's word after something went to the clipboard.
pub(super) const COPIED: &str = "Copied";

/// The next arrival pulse. One count for the whole app: the kit tells flashes apart by the row's id and the pulse, and
/// two tabs' rows share ids ("prop", 7), so a count per editor would let one tab's jump look already played in another.
fn next_pulse() -> u64 {
    static PULSE: AtomicU64 = AtomicU64::new(1);
    PULSE.fetch_add(1, Ordering::Relaxed)
}

/// The pulse row `p` flashes with: the last jump's, when it landed on `p`.
pub(super) fn arrival_pulse(arrival: Option<(usize, u64)>, p: usize) -> Option<u64> {
    arrival.filter(|(at, _)| *at == p).map(|(_, pulse)| pulse)
}

/// The header's confirmation at `now`: the word, while it is less than `CONFIRM_MS` old.
pub(super) fn confirmation(confirmed: Option<(&'static str, Timestamp)>, now: Timestamp) -> Option<&'static str> {
    confirmed.filter(|(_, started)| now.since(*started) < CONFIRM_MS).map(|(word, _)| word)
}

impl AssetEditor {
    /// A jump landed on property `p`: its row flashes once, with a pulse no row has played.
    pub(super) fn mark_arrival(&mut self, p: usize, cx: &mut Context<Self>) {
        self.arrival = Some((p, next_pulse()));
        cx.notify();
    }

    /// The pulse row `p` is drawn with (`PropertyRow::flash`), when the last jump landed on it.
    pub(super) fn row_flash(&self, p: usize) -> Option<u64> {
        arrival_pulse(self.arrival, p)
    }

    /// Something went to the clipboard: the header says `word` for `CONFIRM_MS`.
    pub(super) fn confirm(&mut self, word: &'static str, cx: &mut Context<Self>) {
        self.confirmed = Some((word, clock::now()));
        self.confirm_clear = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(CONFIRM_MS)).await;
            this.update(cx, |e, cx| {
                e.confirmed = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// This asset's name was copied from outside the editor (the palette, the Asset menu, the Explorer's menu): the
    /// header confirms it as it does its own Copy name.
    pub(crate) fn confirm_copied(&mut self, cx: &mut Context<Self>) {
        self.confirm(COPIED, cx);
    }

    /// The header's confirmation now, if one is up.
    pub(super) fn confirmation_now(&self) -> Option<&'static str> {
        confirmation(self.confirmed, clock::now())
    }

    /// Copy name (the header's ⋯ menu): the asset's name goes to the clipboard and the header confirms it.
    pub(super) fn copy_name(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.header.name.to_string()));
        self.confirm(COPIED, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_edt_25_only_the_landed_row_flashes_and_each_jump_is_a_new_pulse() {
        let at = Some((7, 42));
        assert_eq!(arrival_pulse(at, 7), Some(42));
        assert_eq!(arrival_pulse(at, 8), None, "only the landed row");
        assert_eq!(arrival_pulse(None, 7), None);
        let (a, b) = (next_pulse(), next_pulse());
        assert!(b > a, "a jump to the same row again flashes again");
    }

    #[test]
    fn ap_edt_08_the_copy_confirmation_lasts_1_2_s() {
        let up = Some((COPIED, Timestamp(500)));
        assert_eq!(confirmation(up, Timestamp(500)), Some("Copied"));
        assert_eq!(confirmation(up, Timestamp(1699)), Some("Copied"));
        assert_eq!(confirmation(up, Timestamp(1700)), None);
        assert_eq!(confirmation(None, Timestamp(500)), None);
    }
}
