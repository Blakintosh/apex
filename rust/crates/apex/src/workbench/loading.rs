//! The startup load (C# `MainViewModel.RunLiveLoadAsync`, `IndexWaveAsync`, `PublishBatch`; AP-DATA-32, AP-BOOT-20).
//!
//! A background thread reads the install in two waves, `source_data` first and then the other GDT folders, while the
//! deffiles are interpreted beside the first. It hands the UI thread what it has read in drains of at most 200 files
//! every 120 ms plus the tail; each drain is added to the store and shown in the Explorer, with the status line
//! saying "Indexing <wave> · n of total files · n assets". The asset list waits for the whole install before it shows
//! its rows (explorer/view.rs), so nothing moves under the pointer as the waves land. A derived asset's type is resolved once a wave is in.
//! Opening an asset waits until every GDT and the deffiles are in (C# gated it on the schemas); an open asked for
//! sooner is queued (opening.rs). The stock library opens after that, without holding opening up (issue #1).
//!
//! That is the first launch against an install. It leaves the install's index in Apex's own data folder
//! (`ap_files::snapshot`), and a later launch starts from that: every file is checked against the size and time it
//! had, the ones that changed are read again, and the store arrives whole, built on the load thread, instead of in
//! drains. GDTs added to the install since are found by the folder walk, which then runs behind the launch, and
//! come in as a change on disk does.

use std::sync::Arc;

use ap_files::sources::{DrainTiming, WaveBatch};
use ap_gdf::AssetSchema;
use ap_gdt::encoding::GdtEncoding;
use ap_model::store::{AssetStore, GdtLoad};
use futures::StreamExt as _;
use titanium::prelude::*;

use super::{Install, Workbench};
use crate::document::Document;
use crate::guard::GuardedSpawn as _;

/// What the load thread tells the UI thread, in order.
pub(super) enum Step {
    /// No install, or none that reads.
    NotFound,
    /// The install's root: the document is made, with the store the load thread has for it (empty before a full
    /// load; every GDT when the launch had the install's snapshot).
    Found(Box<Found>),
    /// One drain of a wave.
    Batch { wave: &'static str, loads: Vec<GdtLoad>, done: usize, total: usize },
    /// A wave is in: derived types resolve.
    Resolved,
    /// The deffiles, read beside the first wave.
    Schemas(Box<Schemas>),
    /// Every GDT and the deffiles are in: assets open from here.
    Done(Box<Finished>),
    /// The stock library is open (after `Done`).
    Stock(Box<StockReady>),
    /// GDTs the folders hold that the snapshot didn't (after `Done`): read as a change on disk is.
    Late(Vec<std::path::PathBuf>),
}

pub(super) struct Found {
    root: std::path::PathBuf,
    bodies: Arc<ap_files::sources::DiskBodies>,
    store: AssetStore,
}

pub(super) struct Schemas {
    pub(super) schemas: Vec<Arc<AssetSchema>>,
    pub(super) runtime: Arc<ap_gdf::GdfRuntime>,
    pub(super) extensions: Arc<ap_ext::Registry>,
}

pub(super) struct Finished {
    /// Empty until the stock library is open; it fills in place (AP-DATA-41).
    pub(super) shipped: Arc<ap_files::shipped::ShippedAssets>,
}

pub(super) struct StockReady {
    pub(super) stock: ap_stock::StockLibrary,
    pub(super) root: std::path::PathBuf,
}

/// The document being filled while the load runs: the window's own `document` is set when the load ends.
pub(super) struct Filling {
    document: Entity<Document>,
    /// The Explorer has been given the document (at the first rows).
    shown: bool,
}

impl Filling {
    pub(super) fn document(&self) -> &Entity<Document> {
        &self.document
    }
}

/// `1 asset`, `1,234 assets` (C# `Plural`).
pub(crate) fn plural(n: usize, noun: &str) -> String {
    if n == 1 { format!("1 {noun}") } else { format!("{} {noun}s", ap_model::query::group_thousands(n)) }
}

/// The status line while a wave is read (AP-BOOT-20).
pub(crate) fn indexing_line(wave: &str, done: usize, total: usize, assets: usize) -> String {
    format!(
        "Indexing {wave} · {} of {} files · {}",
        ap_model::query::group_thousands(done),
        ap_model::query::group_thousands(total),
        plural(assets, "asset")
    )
}

/// 120 ms and 200 files, as in C#. `APEX_LOAD_DRAIN_MS` and `APEX_LOAD_DRAIN_FILES` slow it down so a harness run can
/// see the wave status on a small fixture (they are no setting; nothing sets them but a test).
fn drain_timing() -> DrainTiming {
    let mut timing = DrainTiming::default();
    let var = |name: &str| std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok());
    if let Some(ms) = var("APEX_LOAD_DRAIN_MS") {
        timing.every = std::time::Duration::from_millis(ms);
    }
    if let Some(files) = var("APEX_LOAD_DRAIN_FILES").filter(|n| *n > 0) {
        timing.max_files = usize::try_from(files).unwrap_or(usize::MAX);
    }
    timing
}

/// Where this install's snapshot is kept; `None` for a run that keeps no files, or with `APEX_NO_INDEX_SNAPSHOT=1`
/// (every launch then reads the install in full).
fn snapshot_file(root: &std::path::Path, enc: GdtEncoding) -> Option<std::path::PathBuf> {
    if std::env::var("APEX_NO_INDEX_SNAPSHOT").is_ok_and(|v| v == "1") {
        return None;
    }
    let folders = ap_files::settings::DataEnv::from_system().folders()?;
    Some(ap_files::snapshot::file_for(&folders.local, root, enc))
}

/// The code page GDTs are read in: the system's ANSI code page, as APE reads them.
pub(crate) fn system_encoding() -> GdtEncoding {
    GdtEncoding::for_code_page(u16::try_from(winx::code_page::ansi_code_page()).unwrap_or(1252))
}

/// A load started before the window existed ([`start_early`]): what it was asked to load, its steps, and its end.
/// `main` holds it until the app exists, then it waits as a global for the workbench's first load.
pub(crate) struct Early {
    remembered: Option<String>,
    stocklib: Option<String>,
    encoding: &'static str,
    steps: futures::channel::mpsc::UnboundedReceiver<Step>,
    ended: futures::channel::oneshot::Receiver<()>,
}

/// The early load, until the workbench takes it.
pub(crate) struct EarlyLoad(pub(crate) Option<Early>);

impl titanium::actions::gpui::Global for EarlyLoad {}

/// Starts the startup load on a thread of its own, from `main` before GPUI starts (which takes 200 ms on its own):
/// the install is found, its index read and the deffiles interpreted while the window is still being made, and the
/// workbench's first [`Workbench::load`] takes the steps over instead of starting again.
pub(crate) fn start_early(remembered: Option<String>, stocklib: Option<String>, preview: bool) -> Option<Early> {
    let enc = system_encoding();
    let (tx, steps) = futures::channel::mpsc::unbounded::<Step>();
    let (ended_tx, ended) = futures::channel::oneshot::channel::<()>();
    let (r, s) = (remembered.clone(), stocklib.clone());
    let spawned = std::thread::Builder::new().name("apex-load".into()).spawn(move || {
        // A panic is logged by the panic hook as background work's is (AP-BOOT-11); the load then ends without `Done`,
        // which the workbench reads as an install that didn't load.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::chrome::crash::background(|| run(r, s, enc, preview, &tx))));
        drop(tx);
        ended_tx.send(()).ok();
    });
    spawned.is_ok().then_some(Early { remembered, stocklib, encoding: enc.name(), steps, ended })
}

/// The early load, when there is one and it was asked for exactly this.
fn take_early(remembered: &Option<String>, stocklib: &Option<String>, enc: GdtEncoding, cx: &mut App) -> Option<Early> {
    let early = cx.try_global::<EarlyLoad>().is_some().then(|| cx.global_mut::<EarlyLoad>().0.take()).flatten()?;
    (early.remembered == *remembered && early.stocklib == *stocklib && early.encoding == enc.name()).then_some(early)
}

/// `preview`: the preview is on, so its GDT scan starts as soon as the install's own load is done (`preview::data`).
fn run(remembered: Option<String>, stocklib: Option<String>, enc: GdtEncoding, preview: bool, tx: &futures::channel::mpsc::UnboundedSender<Step>) {
    let send = |step: Step| {
        tx.unbounded_send(step).ok();
    };
    let began = crate::clock::wall_now();
    let inputs = ap_files::DetectInputs::from_system();
    let probe: Arc<dyn ap_files::Probe> = Arc::new(ap_files::FsProbe);
    let env = ap_files::GameEnvironment::detect(&inputs, remembered.as_deref(), &probe);
    let Some(root) = env.bo3_root().map(std::path::Path::to_path_buf) else {
        send(Step::NotFound);
        return;
    };
    crate::clock::mark("load: install found");
    let guard = ap_files::WriteGuard::from_system();
    let bodies = Arc::new(ap_files::sources::DiskBodies::default());
    let index_file = snapshot_file(&root, enc);
    // What goes to the snapshot file once assets open, and (a launch from the snapshot) the files it held.
    let mut to_write: Option<Vec<u8>> = None;
    let mut held: Option<Vec<std::path::PathBuf>> = None;
    std::thread::scope(|scope| {
        // The deffiles need no GDT data and the first wave needs no schemas: they are read side by side.
        let schemas = scope.spawn(|| {
            let deffiles = ap_files::sources::DeffileDir(root.join("deffiles"));
            // material.awi lays out a material's own fields from its type's techsetdef (APE's
            // AddTechsetdefMaterialEntries); without the library a material shows only its common fields.
            let techsets = techset_library(&root);
            let loaded = ap_gdf::load_all(&deffiles, techsets.clone(), &mut |_| {});
            let schemas: Vec<Arc<AssetSchema>> = loaded.schemas.iter().map(|(_, s)| s.clone()).collect();
            let runtime = Arc::new(ap_gdf::GdfRuntime::new(techsets));
            loaded.register_all(&runtime);
            let extensions = Arc::new(crate::document::discover_extensions(&root));
            Schemas { schemas, runtime, extensions }
        });
        let launch = index_file.as_deref().and_then(|file| ap_files::snapshot::launch(file, &root, enc, &guard, began));
        if let Some(launch) = launch {
            crate::clock::mark(&format!("load: snapshot checked ({} read again, {} gone)", launch.reread, launch.dropped));
            // The whole store, built here: the UI thread is handed it in one piece.
            let mut store = AssetStore::new(bodies.clone(), enc);
            store.add_gdts(launch.loads);
            crate::clock::mark("load: store built");
            send(Step::Found(Box::new(Found { root: root.clone(), bodies: bodies.clone(), store })));
            to_write = launch.rewrite;
            held = Some(launch.paths);
            if let Ok(schemas) = schemas.join() {
                send(Step::Schemas(Box::new(schemas)));
            }
            return;
        }
        send(Step::Found(Box::new(Found { root: root.clone(), bodies: bodies.clone(), store: AssetStore::new(bodies.clone(), enc) })));
        let (first, rest) = ap_files::sources::split_waves(ap_files::enumerate_gdts(&env));
        let mut collector = ap_files::snapshot::Collector::default();
        let mut wave = |sources: &[ap_files::GdtSource], label: &'static str| {
            ap_files::sources::load_wave(sources, enc, &guard, drain_timing(), &mut |b: WaveBatch| {
                collector.add(&b.loads, &b.marks);
                send(Step::Batch { wave: label, loads: b.loads, done: b.done, total: b.total });
            });
            send(Step::Resolved);
        };
        wave(&first, "source_data");
        if let Ok(schemas) = schemas.join() {
            send(Step::Schemas(Box::new(schemas)));
        }
        wave(&rest, "sidecar GDTs");
        to_write = collector.finish(&root, enc, began);
    });
    crate::clock::mark("load: done");
    // The preview's own scan of the GDTs starts now, not beside the load (they would share the cores and the files),
    // and is over about when the window is up.
    if preview {
        crate::preview::warm_data_ahead(root.clone());
    }
    // Assets open from here; the stock library and what the game ships follow.
    let shipped = Arc::new(ap_files::shipped::ShippedAssets::new());
    send(Step::Done(Box::new(Finished { shipped: shipped.clone() })));
    std::thread::scope(|scope| {
        // Behind the launch: the snapshot for the next one, and (a launch from one) the folder walk it skipped.
        scope.spawn(|| {
            let Some(file) = &index_file else { return };
            if let Some(bytes) = &to_write {
                ap_files::snapshot::write(file, bytes).ok();
            }
            let Some(held) = &held else { return };
            let (missing, same) = ap_files::snapshot::missing_from(&ap_files::enumerate_gdts(&env), held);
            if !same {
                // The install's list of GDTs changed: the next launch reads it in full, in the catalog's order.
                std::fs::remove_file(file).ok();
            }
            crate::clock::mark(&format!("load: folders walked ({} new)", missing.len()));
            if !missing.is_empty() {
                send(Step::Late(missing.into_iter().map(|s| s.full_path).collect()));
            }
        });
        let stock = ap_stock::StockLibrary::open(Some(&root), stocklib.as_deref(), None, &ap_stock::StockEnv::from_system());
        // What the game ships: the stock index answers when there is one, else the asset lists (AP-DATA-41).
        shipped.use_install(Some(&root), crate::stock::ships_from(&stock));
        send(Step::Stock(Box::new(StockReady { stock, root: root.clone() })));
    });
}

impl Workbench {
    /// Finds the install and reads it in waves, off the UI thread; each drain lands as it arrives.
    pub(crate) fn load(&mut self, cx: &mut Context<Self>) {
        let enc = self.enc;
        let remembered = crate::persist::settings::snapshot(cx).bo3_root.clone();
        let stocklib = crate::persist::settings::snapshot(cx).stocklib_path.clone();
        // The launch's own load is already running (`start_early`); any later one (Locate…) starts here.
        let (mut rx, early_end, work) = match take_early(&remembered, &stocklib, enc, cx) {
            Some(early) => (early.steps, Some(early.ended), None),
            None => {
                let (tx, rx) = futures::channel::mpsc::unbounded::<Step>();
                // A later load leaves the preview's data as it is.
                (rx, None, Some(cx.guarded_spawn(move || run(remembered, stocklib, enc, false, &tx))))
            }
        };
        self.filling = None;
        // What the early load has already sent is taken in now, before the window's first frame: a launch whose
        // install was read while the window was being made draws it loaded, not empty and then loaded.
        while let Ok(step) = rx.try_recv() {
            self.guard(cx, |this, cx| this.apply_step(step, cx));
        }
        self._load = Some(cx.spawn(async move |this, cx| {
            while let Some(step) = rx.next().await {
                if this.update(cx, |this, cx| this.guard(cx, |this, cx| this.apply_step(step, cx))).is_err() {
                    return;
                }
            }
            // The thread ended: by finishing, or by panicking before it said so.
            if let Some(work) = work {
                work.await;
            }
            if let Some(ended) = early_end {
                ended.await.ok();
            }
            this.update(cx, |this, cx| this.guard(cx, |this, cx| this.load_ended(cx))).ok();
        }));
    }

    fn apply_step(&mut self, step: Step, cx: &mut Context<Self>) {
        match step {
            Step::NotFound => self.not_found(cx),
            Step::Found(found) => {
                let Found { root, bodies, store } = *found;
                // Last session's journal is read while the rest of the install loads.
                self.persist.update(cx, |p, cx| p.open_session_ahead(Some(root.clone()), cx));
                let document = cx.new(|_| {
                    let mut document = Document::new(store);
                    document.root = Some(root);
                    document.bodies = Some(bodies);
                    document
                });
                // Every view follows the document: the tabs' change dots, the Explorer's marks.
                let explorer = self.explorer.clone();
                cx.observe(&document, move |_, _, cx| {
                    explorer.update(cx, |_, cx| cx.notify());
                    cx.notify();
                })
                .detach(); // detach: lives as long as the document, which lives as long as the window
                // A launch from the snapshot has every GDT already; the Explorer is given them when the deffiles
                // are in too (`finish_load`, a moment later), so its rows are built once.
                self.filling = Some(Filling { document, shown: false });
            }
            Step::Batch { wave, loads, done, total } => {
                let Some(filling) = &mut self.filling else { return };
                let assets = filling.document.update(cx, |d, cx| {
                    d.store.add_gdts_unresolved(loads);
                    cx.notify();
                    d.store.records().count()
                });
                if filling.shown {
                    self.explorer.update(cx, |e, cx| e.refresh(cx));
                } else {
                    filling.shown = true;
                    let document = filling.document.clone();
                    self.explorer.update(cx, |e, cx| e.set_document(document, cx));
                }
                self.set_progress(indexing_line(wave, done, total, assets).into(), cx);
            }
            Step::Resolved => {
                let Some(filling) = &self.filling else { return };
                filling.document.update(cx, |d, cx| {
                    d.store.resolve_types();
                    cx.notify();
                });
                self.explorer.update(cx, |e, cx| e.refresh(cx));
            }
            Step::Schemas(schemas) => {
                let Some(filling) = &mut self.filling else { return };
                filling.document.update(cx, |d, cx| {
                    d.installed_extensions = schemas.extensions;
                    d.extensions = d.installed_extensions.enabled(&crate::persist::settings::snapshot(cx).disabled_extensions);
                    d.extensions.check_targets(&schemas.schemas);
                    d.store.set_schemas(schemas.schemas);
                    d.runtime = schemas.runtime;
                    cx.notify();
                });
            }
            Step::Done(done) => self.finish_load(*done, cx),
            Step::Late(paths) => self.persist.update(cx, |p, cx| p.found_on_disk(paths, cx)),
            Step::Stock(ready) => {
                // ── Stock (stock/) ──
                if self.document.is_some() {
                    self.attach_stock(ready.stock, ready.root, cx);
                    self.explorer.update(cx, |e, cx| e.refresh(cx));
                    // ── Preview (preview/): its data loads now, not at the first preview ──
                    cx.defer(crate::preview::prewarm);
                }
            }
        }
    }

    fn not_found(&mut self, cx: &mut Context<Self>) {
        self.filling = None;
        self.install = Install::NotFound;
        self.links_ready(cx);
        self.chrome_loaded(cx);
        cx.notify();
    }

    /// The load thread is gone; if it never said it was done, the install didn't load.
    fn load_ended(&mut self, cx: &mut Context<Self>) {
        if matches!(self.install, Install::Loading) {
            self.clear_progress(cx);
            self.not_found(cx);
        }
    }

    fn finish_load(&mut self, done: Finished, cx: &mut Context<Self>) {
        let Some(filling) = self.filling.take() else { return };
        let Filling { document, shown } = filling;
        document.update(cx, |d, cx| {
            d.shipped = done.shipped;
            cx.notify();
        });
        self.install = Install::Ready;
        if shown {
            self.explorer.update(cx, |e, cx| e.refresh(cx));
        } else {
            self.explorer.update(cx, |e, cx| e.set_document(document.clone(), cx));
        }
        self.clear_progress(cx);
        self.persist.update(cx, |p, cx| p.attach(document.clone(), cx));
        self.document = Some(document);
        self.links_ready(cx);
        self.chrome_loaded(cx);
        self.open_queued(cx);
        crate::clock::mark("ui: assets open");
        cx.notify();
    }
}

/// The install's techsetdefs as the material deffile reads them (the folder the preview's materials use too); `None`
/// when the install has none, so materials keep their common fields.
fn techset_library(root: &std::path::Path) -> Option<Arc<dyn ap_gdf::techset::TechsetdefLibrary>> {
    let dir = ap_render::data::InstallPaths::new(root).techsetdefs;
    let library = ap_render_data::techsets::TechsetdefLibrary::new(&dir).ok()?;
    Some(Arc::new(library))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_boot_20_the_indexing_line_names_the_wave_the_files_and_the_assets() {
        assert_eq!(indexing_line("source_data", 1200, 3456, 98_765), "Indexing source_data · 1,200 of 3,456 files · 98,765 assets");
        assert_eq!(indexing_line("sidecar GDTs", 1, 2, 1), "Indexing sidecar GDTs · 1 of 2 files · 1 asset");
    }
}

