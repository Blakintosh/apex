//! Compare (AP-CMP, AP-DOCK-01..09): a base asset against any number of assets of its type, a row per property and a
//! column per asset, each value what the game sees (own, else inherited, else the default; inherited dimmed). ◀ beside
//! a differing value copies it into the base as one undo step on the base's history; with compare open, Ctrl+Z and
//! Ctrl+Y act on the base. Shown over the editor area, as table mode is.
//!
//! The diff is rebuilt from the store whenever the store moves (an edit, an undo anywhere), so it is never stale.

pub(crate) mod model;
mod view;

use std::collections::HashSet;
use std::sync::Arc;

use ap_model::record::RecordId;
use ap_model::store::AssetStore;
use titanium::actions::Focusable as _;
use titanium::prelude::*;

use crate::clock;
use crate::document::Document;
use model::{Key, Row};

/// What compare tells the workbench.
#[derive(Clone, Debug)]
pub enum CompareEvent {
    Status(SharedString),
    /// The base was written (◀, undo).
    Edited,
    Close,
}

impl EventEmitter<CompareEvent> for CompareView {}

/// The first column for a base compared alone: its parent when it is loaded, else the first other asset of its type
/// by name (AP-DOCK-01).
pub fn first_column(store: &AssetStore, base: RecordId) -> Option<RecordId> {
    let rec = store.record(base);
    rec.parent()
        .and_then(|p| store.find_typed(rec.type_name(), p))
        .filter(|&p| p != base)
        .or_else(|| model::candidates(store, base).first().copied())
}

pub struct CompareView {
    document: Entity<Document>,
    base: RecordId,
    columns: Vec<RecordId>,
    diff_only: bool,
    extensions: Arc<Vec<ap_ext::ExtensionSchema>>,
    keys: Vec<Key>,
    rows: Vec<Row>,
    counts: Vec<usize>,
    /// The store revision and column set the rows were built at (`None`: build again).
    synced: Option<u64>,
    candidates: Vec<RecordId>,
    add: Entity<TextInput>,
    matches: Vec<RecordId>,
    at: Option<usize>,
    grid: GridState,
    matches_scroll: UniformListScrollHandle,
    /// The matches box: a click in it keeps the search (AP-DOCK-05).
    list_focus: titanium::actions::FocusHandle,
    focus: titanium::actions::FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl CompareView {
    pub fn new(
        document: Entity<Document>,
        base: RecordId,
        columns: Vec<RecordId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (extensions, candidates) = {
            let doc = document.read(cx);
            let type_name = doc.store.record(base).type_name().to_owned();
            (doc.extension_schemas(&type_name), model::candidates(&doc.store, base))
        };
        let add = cx.new(|cx| text_input(model::ADD_PLACEHOLDER, window, cx));
        let add_focus = add.read(cx).focus_handle(cx);
        let subscriptions = vec![
            cx.subscribe_in(&add, window, |this: &mut Self, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Change => this.search(cx),
                TextInputEvent::PressEnter { .. } => this.add_highlighted(window, cx),
                _ => {}
            }),
            cx.on_focus_out(&add_focus, window, |this: &mut Self, _, window, cx| this.leave_search(window, cx)),
            cx.observe(&document, |this: &mut Self, _, cx| {
                this.synced = None;
                cx.notify();
            }),
        ];
        let mut view = CompareView {
            document,
            base,
            columns,
            diff_only: true,
            extensions,
            keys: Vec::new(),
            rows: Vec::new(),
            counts: Vec::new(),
            synced: None,
            candidates,
            add,
            matches: Vec::new(),
            at: None,
            grid: GridState::new(),
            matches_scroll: UniformListScrollHandle::new(),
            list_focus: cx.focus_handle(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        view.rebuild(cx);
        view
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    fn base_name(&self, cx: &App) -> String {
        self.document.read(cx).store.record(self.base).name().to_owned()
    }

    /// The rows from the store now (AP-CMP-07: every value read again).
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let doc = self.document.read(cx);
        let store = &doc.store;
        let schema = store.schema(store.record(self.base).type_name()).cloned();
        let assets: Vec<RecordId> = std::iter::once(self.base).chain(self.columns.iter().copied()).collect();
        self.keys = model::keys(store, schema.as_deref(), &self.extensions, &assets);
        let (rows, counts) = model::rows(store, &self.keys, self.base, &self.columns, self.diff_only);
        self.rows = rows;
        self.counts = counts;
        self.synced = Some(store.revision());
    }

    /// Rebuilds when the store moved since the rows were built.
    fn ensure_rows(&mut self, cx: &mut Context<Self>) {
        let revision = self.document.read(cx).store.revision();
        if self.synced != Some(revision) {
            self.rebuild(cx);
        }
    }

    fn set_diff_only(&mut self, on: bool, cx: &mut Context<Self>) {
        self.diff_only = on;
        self.synced = None;
        cx.notify();
    }

    /// ✕ on a column: removing the last one closes compare (AP-DOCK-06).
    fn remove_column(&mut self, id: RecordId, cx: &mut Context<Self>) {
        if !model::drop_column(&mut self.columns, id) {
            cx.emit(CompareEvent::Close);
            return;
        }
        self.synced = None;
        cx.notify();
    }

    // ── Adding a column ─────────────────────────────────────────────────────

    /// Leaving the search box for anything but its own list clears the search (AP-DOCK-05). Focus hasn't landed yet
    /// when focus leaves, so the check waits for it to.
    fn leave_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let _ = this.update(cx, |c, cx| {
                if c.add.read(cx).focus_handle(cx).is_focused(window) || c.list_focus.is_focused(window) {
                    return;
                }
                c.add.update(cx, |input, cx| input.set_value("", window, cx));
                c.search(cx);
            });
        });
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let typed = self.add.read(cx).value().to_string();
        let used: HashSet<RecordId> = std::iter::once(self.base).chain(self.columns.iter().copied()).collect();
        self.matches = model::add_matches(&self.document.read(cx).store, &self.candidates, &used, &typed);
        self.at = (!self.matches.is_empty()).then_some(0);
        cx.notify();
    }

    fn move_highlight(&mut self, down: bool, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let at = self.at.unwrap_or(0);
        let next = if down { (at + 1).min(self.matches.len() - 1) } else { at.saturating_sub(1) };
        self.at = Some(next);
        self.matches_scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn add_highlighted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.at.and_then(|i| self.matches.get(i).copied()) {
            self.add_column(id, window, cx);
        }
    }

    /// Adds `id` as a column and clears the search, the keyboard staying in it (AP-DOCK-05).
    fn add_column(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        if id != self.base && !self.columns.contains(&id) {
            self.columns.push(id);
            self.synced = None;
        }
        self.add.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.search(cx);
    }

    /// Esc in the search: clears it first; the next Esc closes compare.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.add.read(cx).value().is_empty() {
            cx.emit(CompareEvent::Close);
        } else {
            self.add.update(cx, |input, cx| input.set_value("", window, cx));
            self.search(cx);
        }
    }

    // ── ◀ and undo ──────────────────────────────────────────────────────────

    /// ◀ on row `row`'s cell in column `column` (AP-CMP-05).
    fn take(&mut self, key: usize, column: usize, cx: &mut Context<Self>) {
        let Some(&id) = self.columns.get(column) else { return };
        let Some(k) = self.keys.get(key).cloned() else { return };
        let (base, extensions) = (self.base, self.extensions.clone());
        let changed = self.document.update(cx, |d, cx| {
            let value = model::value_of(&d.store, id, &k).value;
            let changes = model::take(&mut d.store, &extensions, base, &k, &value, clock::now());
            if !changes.is_empty() {
                cx.notify();
            }
            !changes.is_empty()
        });
        if changed {
            self.synced = None;
            cx.emit(CompareEvent::Edited);
            cx.notify();
        }
    }

    /// Ctrl+Z / Ctrl+Y with compare open: the base's own history (AP-UNDO-18, AP-DOCK-09).
    pub fn history(&mut self, undo: bool, _: &mut Window, cx: &mut Context<Self>) {
        let base = self.base;
        let stepped = self.document.update(cx, |d, cx| {
            let out = if undo { d.store.undo_record(base, clock::now()) } else { d.store.redo_record(base) };
            if out.is_some() {
                cx.notify();
            }
            out
        });
        let Some(step) = stepped else { return };
        self.synced = None;
        let text = model::history_status(undo, step.changes.len(), &self.base_name(cx));
        cx.emit(CompareEvent::Status(text.into()));
        cx.emit(CompareEvent::Edited);
        cx.notify();
    }
}
