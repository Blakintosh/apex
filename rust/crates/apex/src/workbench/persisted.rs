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
        BenchState {
            // A shipped asset's tab is not part of the session: the journal knows only GDT assets.
            tabs: self.tabs.open.iter().filter(|t| !self.is_stock_id(t.id, cx)).map(|t| (t.id, t.preview)).collect(),
            active: self.tabs.active_id().filter(|&id| !self.is_stock_id(id, cx)).and_then(|id| {
                self.tabs.open.iter().filter(|t| !self.is_stock_id(t.id, cx)).position(|t| t.id == id)
            }),
            inspector: self.inspector,
        }
    }

    fn on_persist(&mut self, event: &PersistEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            PersistEvent::Note(text) => self.set_note(text.clone(), cx),
            PersistEvent::Progress(text) => {
                self.note = Some(text.clone());
                self._note_clear = None;
                cx.notify();
            }
            PersistEvent::OpenTabs { tabs, active } => {
                for (id, preview) in tabs {
                    self.open_asset(*id, *preview, window, cx);
                }
                if let Some(i) = active.and_then(|a| self.tabs.open.iter().position(|t| t.id == a)) {
                    self.tabs.select(i);
                    cx.notify();
                }
            }
            PersistEvent::Close(ids) => self.close_records(ids),
            PersistEvent::ShowChanged => {
                let input = self.explorer.read(cx).input.clone();
                input.update(cx, |i, cx| {
                    i.replace_all("is:changed ", window, cx);
                    i.focus(window, cx);
                });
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
