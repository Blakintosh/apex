//! The workbench's side of persistence (`crate::persist`): making the `Persist` entity, telling it what the
//! workbench shows (tabs, the active asset, the Inspector), and doing what it asks (status lines, reopened tabs,
//! closed tabs, the changed assets listed).

use ap_model::record::RecordId;
use titanium::prelude::*;

use super::Workbench;
use crate::persist::{BenchState, Persist, PersistEvent};

impl Workbench {
    /// The persistence entity and its two links to the workbench.
    pub(super) fn make_persist(window: &mut Window, cx: &mut Context<Self>) -> (Entity<Persist>, Vec<Subscription>) {
        let persist = cx.new(|cx| Persist::new(window, cx));
        let events = cx.subscribe_in(&persist, window, |this: &mut Self, _, event: &PersistEvent, window, cx| {
            this.on_persist(event, window, cx);
        });
        // Every workbench change: the tabs and the Inspector the session keeps. Cheap: a few ids compared.
        let target = persist.clone();
        let follow = cx.observe_self(move |this: &mut Self, cx| {
            let state = this.bench_state(cx);
            target.update(cx, |p, cx| p.bench_changed(state, cx));
        });
        (persist, vec![events, follow])
    }

    fn bench_state(&self, cx: &App) -> BenchState {
        // A shipped asset's tab is not part of the session: the journal knows only GDT assets.
        BenchState::of_tabs(
            self.tabs.open.iter().map(|t| (t.id, t.preview)),
            self.tabs.active_id(),
            self.inspector,
            |id| self.is_stock_id(id, cx),
        )
    }

    fn on_persist(&mut self, event: &PersistEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            PersistEvent::Note(text) => self.set_note(text.clone(), cx),
            PersistEvent::Progress(text) => self.set_progress(text.clone(), cx),
            PersistEvent::ClearProgress => self.clear_progress(cx),
            PersistEvent::OpenTabs { tabs, active } => {
                // One tab per dispatcher turn (AP-SESS-12): a long list never holds the window up, and each tab
                // draws before the next opens. The active one is chosen after the last.
                let (rest, active) = (tabs.clone(), *active);
                cx.spawn_in(window, async move |this, cx| {
                    for (id, preview) in rest {
                        let opened = this.update_in(cx, |this, window, cx| {
                            this.open_asset(id, preview, window, cx);
                            cx.notify();
                        });
                        if opened.is_err() {
                            return;
                        }
                        cx.background_executor().timer(std::time::Duration::ZERO).await;
                    }
                    this.update(cx, |this, cx| {
                        if let Some(i) = active.and_then(|a| this.tabs.open.iter().position(|t| t.id == a)) {
                            this.tabs.select(i);
                            cx.notify();
                        }
                        crate::clock::mark(&format!("session: {} tabs open", this.tabs.open.len()));
                    })
                    .ok();
                })
                .detach();
            }
            PersistEvent::Close(ids) => self.close_records(ids),
            PersistEvent::ShowChanged => {
                let input = self.explorer.read(cx).input.clone();
                input.update(cx, |i, cx| {
                    i.replace_all("is:changed ", window, cx);
                    i.focus(window, cx);
                });
            }
            PersistEvent::DiskGdtsChanged { reload } => {
                crate::preview::disk_gdts_changed(*reload, cx);
            }
        }
        cx.notify();
    }

    /// A message that isn't an error, as a banner (an `asset://` link that found nothing, a stock refusal).
    pub(crate) fn notice(&mut self, text: String, cx: &mut Context<Self>) {
        self.persist.update(cx, |p, cx| p.notice(text, cx));
    }

    fn close_records(&mut self, ids: &[RecordId]) {
        while let Some(i) = self.tabs.open.iter().position(|t| ids.contains(&t.id)) {
            self.tabs.close(i);
        }
        self.forget_closed();
    }
}
