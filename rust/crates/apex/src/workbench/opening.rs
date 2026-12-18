//! How a selection in the Explorer becomes an open tab (issue #1: skimming the list stalled on every step).
//!
//! - A lone click opens at once. Steps that come close together (a held arrow key, a run of clicks) move the
//!   Explorer's selection at once but open only the last one, once the steps pause for `SETTLE`: building a weapon's
//!   editor costs more than the key-repeat interval, so opening every step queued the keys up.
//! - Enter or a double-click (kept tabs) always open at once.
//! - An open asked for while the GDTs are still loading is remembered and happens when they are in, with a note
//!   saying so, instead of being dropped.

use std::time::Duration;

use ap_model::record::{RecordId, Timestamp};
use titanium::prelude::*;

use super::Workbench;

/// How long the steps must pause before the last one opens.
const SETTLE: Duration = Duration::from_millis(120);
/// Steps closer together than this are a burst (key repeat runs at about 33 ms; a fast double step at about 100).
const BURST: Duration = Duration::from_millis(160);

#[derive(Default)]
pub(crate) struct Opening {
    /// When the Explorer last asked to open an asset as the preview tab.
    last_step: Option<Timestamp>,
    /// The burst's last asset, opening once the steps pause.
    settling: Option<Task<()>>,
    /// Asked for while the GDTs were loading: opened when they are in.
    pub(super) queued: Option<(RecordId, bool)>,
}

/// Whether a step at `now` belongs to a burst that started with a step at `last`.
pub(crate) fn in_burst(last: Option<Timestamp>, now: Timestamp) -> bool {
    last.is_some_and(|t| u128::from(now.0.saturating_sub(t.0)) < BURST.as_millis())
}

impl Workbench {
    /// The Explorer asked to open `id`: a kept tab opens now, a preview tab now or once a burst of steps pauses.
    pub(crate) fn open_from_explorer(&mut self, id: RecordId, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        let now = crate::clock::now();
        let burst = preview && (in_burst(self.opening.last_step, now) || self.opening.settling.is_some());
        self.opening.last_step = preview.then_some(now);
        if !burst {
            self.opening.settling = None;
            self.open_asset(id, preview, window, cx);
            return;
        }
        // A newer step replaces the waiting one: dropping its task cancels it.
        self.opening.settling = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update_in(cx, |this, window, cx| {
                this.opening.settling = None;
                this.open_asset(id, true, window, cx);
            })
            .ok();
        }));
    }

    /// The GDTs are in: the open asked for during the load happens now.
    pub(super) fn open_queued(&mut self, cx: &mut Context<Self>) {
        let Some((id, preview)) = self.opening.queued.take() else { return };
        let (window, bench) = (self.chrome.window(), cx.entity());
        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    bench.update(cx, |b, cx| b.guard(cx, |b, cx| b.open_asset(id, preview, window, cx)));
                })
                .ok();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_1_steps_close_together_are_a_burst_and_a_lone_step_is_not() {
        let at = |ms| Timestamp(ms);
        assert!(!in_burst(None, at(1_000)), "the first step opens at once");
        assert!(in_burst(Some(at(1_000)), at(1_033)), "key repeat");
        assert!(!in_burst(Some(at(1_000)), at(1_400)), "a click a moment later opens at once");
    }
}
