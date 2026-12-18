//! Opening a stock asset (AP-LIB-08, AP-LIB-09, AP-LIB-12): a tab of a stock record, read-only. The workbench makes the
//! record when a stock row is picked (one per engine type and name: a tab opened twice is one tab), and this reads what
//! the tab shows from the helper: the fields (`describe`, 250 ms after the tab opens, so stepping through results
//! doesn't read each one), the preview caches, then the dependencies for the Uses list. Each answer lands in the
//! document's record and the tab's panel; a failure lands as the form's sentence. A stock asset is never a recent and
//! never pinned, and it is not in the session journal.

use std::collections::HashMap;
use std::time::Duration;

use ap_model::record::RecordId;
use ap_stock::types::{display_type, kind_of_apex};
use ap_stock::{DepsRequest, StockBackend as _, StockDeps, StockDescription, StockError, StockLibrary, StockOrigin};
use titanium::prelude::*;

use super::panel::{self, UseTarget};
use super::{Changed, Job, Note, Stock, spawn_call, targets};
use crate::document::Document;
use crate::workbench::Workbench;

/// How long a stock tab stays open before its fields are read (AP-LIB-12).
pub const READ_DELAY: Duration = Duration::from_millis(250);

impl Document {
    /// The record standing for a shipped asset: one per engine type and name, with the origin the tab is read into.
    pub fn stock_record(&mut self, engine_type: &str, name: &str, zones: &[String]) -> RecordId {
        let id = self.store.stock_record(engine_type, name, &display_type(engine_type));
        self.stock_origins.entry(id).or_insert_with(|| StockOrigin::new(engine_type, name, zones.to_vec()));
        id
    }

}

/// A tab's read in flight: the 250 ms wait, then the calls in turn.
#[derive(Default)]
struct Reading {
    /// The 250 ms wait; dropping it (the tab closed) means the read never starts.
    _delay: Option<Task<()>>,
    call: Option<Job>,
}

/// The workbench's stock state.
#[derive(Default)]
pub struct StockUi {
    pub stock: Option<Entity<Stock>>,
    reads: HashMap<RecordId, Reading>,
    /// A dialog being prepared (the maps and mods it offers are looked for off the UI thread).
    pub opening: Option<Task<()>>,
    /// What the open dialog tells the window.
    pub dialog_subs: Vec<Subscription>,
    _follow: Option<Subscription>,
    _notes: Option<Subscription>,
}

impl StockUi {
    /// Stops the reads of tabs that closed.
    pub fn keep_only(&mut self, open: &[RecordId]) {
        self.reads.retain(|id, _| open.contains(id));
    }
}

impl Workbench {
    /// The install loaded: makes the app's stock entity over `library`, shows it to the Explorer, brings the index up
    /// to date in the background (cheap when nothing changed; a first index only when asked, AP-LIB-04) and follows its
    /// changes.
    pub(crate) fn attach_stock(&mut self, library: StockLibrary, root: std::path::PathBuf, cx: &mut Context<Self>) {
        // A new stock library: Stock sounds shows the old one's rows, so it closes (AP-SND-14).
        self.overlays.sounds = None;
        let stock = Stock::install(library, Some(root), None, cx);
        let follow = cx.subscribe(&stock, |this: &mut Self, _, _: &Changed, cx| this.stock_changed(cx));
        self.stock_ui.stock = Some(stock.clone());
        self.stock_ui._follow = Some(follow);
        self.stock_ui._notes = Some(cx.subscribe(&stock, |this: &mut Self, _, Note(text): &Note, cx| this.set_note(text.clone().into(), cx)));
        let library = stock.read(cx).library.clone();
        self.explorer.update(cx, |e, cx| super::explorer::attach(e, stock, cx));
        library.start_refresh(false);
        library.start_status_refresh();
    }

    /// The library's state, progress or status moved: the status line shows an index's progress, and the open stock
    /// tabs follow (their buttons, their banner, the Use in map note).
    fn stock_changed(&mut self, cx: &mut Context<Self>) {
        let Some(stock) = self.stock_ui.stock.clone() else { return };
        let progress = stock.read(cx).library.progress();
        if !progress.is_empty() {
            self.set_progress(progress.into(), cx);
        } else if self.status_line.text().is_some_and(|n| n.starts_with("Indexing stock") || n.starts_with("Refreshing stock")) {
            self.status_line.expire();
            self._note_clear = None;
        }
        // A new index answers what the game ships from now on (AP-DATA-41).
        if let Some(document) = &self.document {
            let shipped = document.read(cx).shipped.clone();
            shipped.use_database(super::ships_from(&stock.read(cx).library));
        }
        self.refresh_stock_panels(cx);
        cx.notify();
    }

    /// Whether `id` is a stock record.
    pub(crate) fn is_stock_id(&self, id: RecordId, cx: &App) -> bool {
        self.document.as_ref().is_some_and(|d| d.read(cx).store.is_stock(id))
    }

    /// A stock tab opened (or came back): reads it once, and shows what has been read.
    pub(crate) fn on_opened_stock(&mut self, id: RecordId, cx: &mut Context<Self>) {
        if !self.is_stock_id(id, cx) {
            return;
        }
        self.begin_stock_read(id, cx);
        self.push_panel(id, cx);
    }

    fn begin_stock_read(&mut self, id: RecordId, cx: &mut Context<Self>) {
        let (Some(doc), Some(stock)) = (self.document.clone(), self.stock_ui.stock.clone()) else { return };
        let can_ask = stock.read(cx).can_ask();
        let finished = doc.update(cx, |d, _| {
            let Some(origin) = d.stock_origins.get_mut(&id) else { return true };
            if origin.description.is_some() || (!origin.problem.is_empty() && !origin.loading) {
                return true;
            }
            if !can_ask {
                origin.loading = false;
                origin.problem = "The stock helper isn't installed.".to_owned();
                return true;
            }
            false
        });
        if finished || self.stock_ui.reads.contains_key(&id) {
            self.push_panel(id, cx);
            return;
        }
        // Stepping through results opens one preview tab after another: a read starts only for a tab that stays.
        let delay = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(READ_DELAY).await;
            this.update(cx, |this, cx| this.stock_describe(id, cx)).ok();
        });
        self.stock_ui.reads.insert(id, Reading { _delay: Some(delay), call: None });
    }

    fn stock_describe(&mut self, id: RecordId, cx: &mut Context<Self>) {
        if !self.tabs.open.iter().any(|t| t.id == id) {
            self.stock_ui.reads.remove(&id);
            return;
        }
        let (Some(doc), Some(stock)) = (self.document.clone(), self.stock_ui.stock.clone()) else { return };
        let Some((engine, name)) = doc.read(cx).stock_origins.get(&id).map(|o| (o.engine_type.clone(), o.name.clone())) else {
            return;
        };
        let library = stock.read(cx).library.clone();
        let job = spawn_call(
            cx,
            move |cancel| library.describe(&engine, &name, None, cancel),
            move |this: &mut Self, answer: Result<StockDescription, StockError>, cx| match answer {
                Ok(description) => this.apply_description(id, &description, cx),
                Err(StockError::Cancelled) => {}
                Err(error) => this.stock_read_failed(id, error.to_string(), cx),
            },
        );
        if let Some(reading) = self.stock_ui.reads.get_mut(&id) {
            reading.call = Some(job);
        }
    }

    fn stock_read_failed(&mut self, id: RecordId, why: String, cx: &mut Context<Self>) {
        if let Some(doc) = self.document.clone() {
            // Notified: the preview re-reads the origin and swaps "Reading…" for why there's none.
            doc.update(cx, |d, cx| {
                if let Some(origin) = d.stock_origins.get_mut(&id) {
                    origin.loading = false;
                    origin.problem = why;
                }
                cx.notify();
            });
        }
        self.push_panel(id, cx);
    }

    /// The fields arrived: the record takes them and the deffile type they belong to, the tab lays itself out again,
    /// and the preview caches are asked for before the dependencies (what the tab shows first shouldn't wait behind a
    /// closure walk).
    fn apply_description(&mut self, id: RecordId, description: &StockDescription, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else { return };
        doc.update(cx, |d, cx| {
            let engine = d.stock_origins.get(&id).map(|o| o.engine_type.clone()).unwrap_or_default();
            if let Some(origin) = d.stock_origins.get_mut(&id) {
                origin.description = Some(description.clone());
                origin.loading = false;
            }
            let type_name = panel::type_of(description).unwrap_or_else(|| display_type(&engine));
            d.store.fill_stock(id, &type_name, panel::values_of(description));
            // Notified: the preview re-picks its subjects, so the first open shows the asset (not "no helper").
            cx.notify();
        });
        if let Some(editor) = self.editors.get(&id).cloned() {
            editor.update(cx, |e, cx| e.rebuild(cx));
        }
        self.push_panel(id, cx);
        self.stock_cache(id, cx);
    }

    fn stock_cache(&mut self, id: RecordId, cx: &mut Context<Self>) {
        let (Some(doc), Some(stock)) = (self.document.clone(), self.stock_ui.stock.clone()) else { return };
        let Some((engine, name)) = doc.read(cx).stock_origins.get(&id).map(|o| (o.engine_type.clone(), o.name.clone())) else {
            return;
        };
        if !self.tabs.open.iter().any(|t| t.id == id) {
            return;
        }
        let library = stock.read(cx).library.clone();
        if !StockLibrary::has_preview_cache(&ap_stock::types::kind_of_engine(&engine)) {
            self.stock_deps(id, cx);
            return;
        }
        // The preview pane asks for the same caches; the helper answers once and the other waits for it.
        let job = spawn_call(
            cx,
            move |cancel| library.cache(&engine, &name, cancel).is_ok(),
            move |this: &mut Self, _: bool, cx| this.stock_deps(id, cx),
        );
        if let Some(reading) = self.stock_ui.reads.get_mut(&id) {
            reading.call = Some(job);
        }
    }

    fn stock_deps(&mut self, id: RecordId, cx: &mut Context<Self>) {
        let (Some(doc), Some(stock)) = (self.document.clone(), self.stock_ui.stock.clone()) else { return };
        let Some((engine, name)) = doc.read(cx).stock_origins.get(&id).map(|o| (o.engine_type.clone(), o.name.clone())) else {
            return;
        };
        let (library, bo3) = {
            let s = stock.read(cx);
            (s.library.clone(), s.bo3.clone())
        };
        let preferred = crate::persist::settings::snapshot(cx).clone_target.clone();
        doc.update(cx, |d, _| {
            if let Some(origin) = d.stock_origins.get_mut(&id) {
                origin.deps_loading = true;
                origin.deps_note.clear();
            }
        });
        self.push_panel(id, cx);
        let job = spawn_call(
            cx,
            move |cancel| -> Result<StockDeps, String> {
                let Some(target) = targets(bo3.as_deref(), preferred.as_deref()).into_iter().next() else {
                    return Err("What this uses is read against a map or mod: there is none to read it against.".to_owned());
                };
                let request = DepsRequest { asset_type: engine, name, map: target.argument, ..DepsRequest::default() };
                library.deps(&request, cancel).map_err(|e| match e {
                    StockError::Cancelled => String::new(),
                    other => format!("Couldn't read what this uses: {other}"),
                })
            },
            move |this: &mut Self, answer: Result<StockDeps, String>, cx| {
                let Some(doc) = this.document.clone() else { return };
                doc.update(cx, |d, _| {
                    if let Some(origin) = d.stock_origins.get_mut(&id) {
                        origin.deps_loading = false;
                        match answer {
                            Ok(deps) => origin.deps = Some(deps),
                            Err(note) => origin.deps_note = note,
                        }
                    }
                });
                this.push_panel(id, cx);
            },
        );
        if let Some(reading) = self.stock_ui.reads.get_mut(&id) {
            reading.call = Some(job);
        }
    }

    /// Hands the tab's editor what the record has read so far.
    pub(crate) fn push_panel(&mut self, id: RecordId, cx: &mut Context<Self>) {
        let (Some(doc), Some(stock), Some(editor)) =
            (self.document.clone(), self.stock_ui.stock.clone(), self.editors.get(&id).cloned())
        else {
            return;
        };
        let built = {
            let d = doc.read(cx);
            let Some(origin) = d.stock_origins.get(&id) else { return };
            let s = stock.read(cx);
            let db = s.library.db();
            let uses = origin
                .deps
                .as_ref()
                .map(|deps| {
                    panel::uses_of(deps, |kind, name| {
                        d.store
                            .all_named(name)
                            .iter()
                            .copied()
                            .find(|&r| kind_of_apex(d.store.record(r).type_name()) == kind)
                    })
                })
                .unwrap_or_default();
            panel::build_panel(origin, db.as_deref(), s.use_ok(), &s.use_note(), uses)
        };
        editor.update(cx, |e, cx| e.set_stock(built, cx));
    }

    fn refresh_stock_panels(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<RecordId> = self.tabs.open.iter().map(|t| t.id).filter(|id| self.is_stock_id(*id, cx)).collect();
        for id in ids {
            self.push_panel(id, cx);
        }
    }

    /// A Uses row was picked: the local asset, or the stock asset it names (as a preview tab).
    pub(crate) fn open_use(&mut self, target: &UseTarget, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            UseTarget::Local(id) => self.open_asset(*id, true, window, cx),
            UseTarget::Stock { engine_type, name, zones } => {
                let Some(doc) = self.document.clone() else { return };
                let id = doc.update(cx, |d, _| d.stock_record(engine_type, name, zones));
                self.open_asset(id, true, window, cx);
            }
        }
    }

    /// The stock asset behind a hit, opened (a link, a Uses row): kept or as the preview tab.
    pub(crate) fn open_stock_hit(
        &mut self,
        hit: &ap_stock::StockHit,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<RecordId> {
        let doc = self.document.clone()?;
        let id = doc.update(cx, |d, _| d.stock_record(&hit.engine_type, &hit.name, &hit.zones));
        self.open_asset(id, preview, window, cx);
        Some(id)
    }
}
