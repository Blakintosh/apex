//! The startup load (C# `MainViewModel.RunLiveLoadAsync`, `IndexWaveAsync`, `PublishBatch`; AP-DATA-32, AP-BOOT-20).
//!
//! A background thread reads the install in two waves, `source_data` first and then the other GDT folders, while the
//! deffiles are interpreted beside the first. It hands the UI thread what it has read in drains of at most 200 files
//! every 120 ms plus the tail; each drain is added to the store and shown in the Explorer, with the status line
//! saying "Indexing <wave> · n of total files · n assets". A derived asset's type is resolved once a wave is in.
//! Opening an asset waits until every GDT and the deffiles are in (C# gated it on the schemas); an open asked for
//! sooner is queued (opening.rs). The stock library opens after that, without holding opening up (issue #1).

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
    /// The install's root: the document is made, empty.
    Found(std::path::PathBuf),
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

/// The status once everything is in (C# `Status` at the end of `RunLiveLoadAsync`), with how long launch to openable
/// took, so a slow start shows on the user's own install.
pub(crate) fn loaded_line(gdts: usize, assets: usize, took: Option<std::time::Duration>) -> String {
    let line = format!("Loaded {} · {} from Black Ops III", plural(gdts, "GDT"), plural(assets, "asset"));
    match took {
        Some(t) => format!("{line} in {:.1} s", t.as_secs_f64()),
        None => line,
    }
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

fn run(remembered: Option<String>, stocklib: Option<String>, enc: GdtEncoding, tx: &futures::channel::mpsc::UnboundedSender<Step>) {
    let send = |step: Step| {
        tx.unbounded_send(step).ok();
    };
    let inputs = ap_files::DetectInputs::from_system();
    let probe: Arc<dyn ap_files::Probe> = Arc::new(ap_files::FsProbe);
    let env = ap_files::GameEnvironment::detect(&inputs, remembered.as_deref(), &probe);
    let Some(root) = env.bo3_root().map(std::path::Path::to_path_buf) else {
        send(Step::NotFound);
        return;
    };
    send(Step::Found(root.clone()));
    let (first, rest) = ap_files::sources::split_waves(ap_files::enumerate_gdts(&env));
    let guard = ap_files::WriteGuard::from_system();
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
            let extensions =
                Arc::new(crate::document::extensions_dir().map_or_else(ap_ext::Registry::default, |d| ap_ext::Registry::load(&d)));
            extensions.check_targets(&schemas);
            Schemas { schemas, runtime, extensions }
        });
        let wave = |sources: &[ap_files::GdtSource], label: &'static str| {
            ap_files::sources::load_wave(sources, enc, &guard, drain_timing(), &mut |b: WaveBatch| {
                send(Step::Batch { wave: label, loads: b.loads, done: b.done, total: b.total });
            });
            send(Step::Resolved);
        };
        wave(&first, "source_data");
        if let Ok(schemas) = schemas.join() {
            send(Step::Schemas(Box::new(schemas)));
        }
        wave(&rest, "sidecar GDTs");
    });
    // Assets open from here; the stock library and what the game ships follow.
    let shipped = Arc::new(ap_files::shipped::ShippedAssets::new());
    send(Step::Done(Box::new(Finished { shipped: shipped.clone() })));
    let stock = ap_stock::StockLibrary::open(Some(&root), stocklib.as_deref(), None, &ap_stock::StockEnv::from_system());
    // What the game ships: the stock index answers when there is one, else the asset lists (AP-DATA-41).
    shipped.use_install(Some(&root), crate::stock::ships_from(&stock));
    send(Step::Stock(Box::new(StockReady { stock, root })));
}

impl Workbench {
    /// Finds the install and reads it in waves, off the UI thread; each drain lands as it arrives.
    pub(crate) fn load(&mut self, cx: &mut Context<Self>) {
        let enc = self.enc;
        let remembered = crate::persist::settings::snapshot(cx).bo3_root.clone();
        let stocklib = crate::persist::settings::snapshot(cx).stocklib_path.clone();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Step>();
        let work = cx.guarded_spawn(move || run(remembered, stocklib, enc, &tx));
        self.filling = None;
        self._load = Some(cx.spawn(async move |this, cx| {
            while let Some(step) = rx.next().await {
                if this.update(cx, |this, cx| this.guard(cx, |this, cx| this.apply_step(step, cx))).is_err() {
                    return;
                }
            }
            // The thread ended: by finishing, or by panicking before it said so.
            work.await;
            this.update(cx, |this, cx| this.guard(cx, |this, cx| this.load_ended(cx))).ok();
        }));
    }

    fn apply_step(&mut self, step: Step, cx: &mut Context<Self>) {
        match step {
            Step::NotFound => self.not_found(cx),
            Step::Found(root) => {
                let bodies = Arc::new(ap_files::sources::DiskBodies::default());
                let document = cx.new(|_| {
                    let mut document = Document::new(AssetStore::new(bodies.clone(), self.enc));
                    document.root = Some(root);
                    document.bodies = Some(bodies.clone());
                    document
                });
                // Every view follows the document: the tabs' change dots, the Explorer's marks.
                let explorer = self.explorer.clone();
                cx.observe(&document, move |_, _, cx| {
                    explorer.update(cx, |_, cx| cx.notify());
                    cx.notify();
                })
                .detach(); // detach: lives as long as the document, which lives as long as the window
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
                    for schema in schemas.schemas {
                        d.store.set_schema(schema);
                    }
                    d.runtime = schemas.runtime;
                    d.extensions = schemas.extensions;
                    cx.notify();
                });
            }
            Step::Done(done) => self.finish_load(*done, cx),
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
        let (gdts, assets) = document.update(cx, |d, cx| {
            d.shipped = done.shipped;
            cx.notify();
            (d.store.gdts().count(), d.store.records().count())
        });
        let took = Some(std::time::Duration::from_millis(crate::clock::now().0));
        self.install = Install::Ready { gdts, assets, took };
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

    #[test]
    fn ap_boot_20_the_final_line_says_the_gdts_and_assets_from_black_ops_iii() {
        assert_eq!(loaded_line(1_234, 56_789, None), "Loaded 1,234 GDTs · 56,789 assets from Black Ops III");
        assert_eq!(loaded_line(1, 1, None), "Loaded 1 GDT · 1 asset from Black Ops III");
        let took = Some(std::time::Duration::from_millis(1_240));
        assert_eq!(loaded_line(2, 3, took), "Loaded 2 GDTs · 3 assets from Black Ops III in 1.2 s");
    }
}

