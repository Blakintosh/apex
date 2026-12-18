//! The Explorer's pane as a cached view of its own (view.rs draws it), so a frame that changes something else (a
//! keystroke or the caret's blink in an editor field, the preview, the status bar) reuses the Explorer's last frame
//! instead of laying out its search box, facets and the rows in view again.
//!
//! It redraws when the Explorer is notified (its rows, its search, the document it follows: the workbench notifies the
//! Explorer on every change of the document), when the stock library it lists from is, and when the few things of the
//! workbench it reads move: whether the install is loading, the pane's width, the active tab. The workbench's other
//! notifies (the status line, a tab pinned) leave it be.

use titanium::actions::gpui::EntityId;
use titanium::prelude::*;

use super::Explorer;
use crate::workbench::{Install, Workbench};

/// What the pane reads from the workbench.
#[derive(Clone, Copy, Debug, PartialEq)]
struct BenchKey {
    loading: bool,
    width: u64,
    active: Option<ap_model::record::RecordId>,
}

fn bench_key(b: &Workbench) -> BenchKey {
    BenchKey {
        loading: matches!(b.install, Install::Loading),
        width: b.chrome.explorer_width.to_bits(),
        active: b.tabs.active_id(),
    }
}

pub(crate) struct ExplorerPane {
    bench: WeakEntity<Workbench>,
    shown: Option<BenchKey>,
    /// The stock library the Explorer lists from, followed once it exists.
    stock: Option<(EntityId, Subscription)>,
    _follow: Vec<Subscription>,
}

impl ExplorerPane {
    pub(crate) fn new(bench: &Entity<Workbench>, explorer: &Entity<Explorer>, cx: &mut Context<Self>) -> Self {
        let follow = vec![
            cx.observe(explorer, |this: &mut Self, explorer, cx| {
                this.follow_stock(&explorer, cx);
                cx.notify();
            }),
            cx.observe(bench, |this: &mut Self, bench, cx| {
                if this.shown != Some(bench_key(bench.read(cx))) {
                    cx.notify();
                }
            }),
        ];
        ExplorerPane { bench: bench.downgrade(), shown: None, stock: None, _follow: follow }
    }

    fn follow_stock(&mut self, explorer: &Entity<Explorer>, cx: &mut Context<Self>) {
        let now = explorer.read(cx).stock.stock.clone();
        if now.as_ref().map(Entity::entity_id) == self.stock.as_ref().map(|(id, _)| *id) {
            return;
        }
        self.stock = now.map(|s| (s.entity_id(), cx.observe(&s, |_, _, cx| cx.notify())));
    }
}

impl Render for ExplorerPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(bench) = self.bench.upgrade() else { return vstack().into_any_element() };
        self.shown = Some(bench_key(bench.read(cx)));
        let explorer = bench.read(cx).explorer.clone();
        self.follow_stock(&explorer, cx);
        let card = bench.update(cx, |b, cx| b.render_explorer(cx).into_any_element());
        if explorer.update(cx, |e, _| std::mem::take(&mut e.focus_pending)) {
            focus_tree("explorer", window, cx);
        }
        vstack().fill().child(card).into_any_element()
    }
}
