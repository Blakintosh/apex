//! Create local copy (AP-LIB-11): which map or mod a stock asset goes into, what it is called, which GDT holds its
//! entries, what comes with it (the helper's dependency tree and what a copy does with each asset), then the copy with
//! its progress, the zone lines to add, Undo, and `gdtdb /update` so the linker sees the change. The helper decides
//! everything; this asks and shows (C# `StockCloneViewModel`).

pub mod plan;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use ap_model::query::{gdt_folder, short_gdt};
use ap_model::record::RecordId;
use ap_stock::{
    CloneTarget, DepsRequest, GdtDbUpdate, StockBackend as _, StockDeps, StockError, StockExtractRequest, StockExtractResult, StockHeader, StockOrigin,
    StockProgress, StockUndoResult, UPDATE_TIMEOUT, run_gdtdb_update,
};
use futures::StreamExt as _;
use titanium::prelude::*;

use self::plan::{DepRow, Plan};
use super::{Job, Stock, spawn_call_in, targets};
use crate::guard::GuardedSpawn as _;
use crate::document::Document;
use crate::workbench::Workbench;

/// Where the dialog is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Asking the helper for the dependencies against the picked target.
    Planning,
    Ready,
    Running,
    Done,
    /// Nothing to plan: no map or mod to copy into, or the helper failed.
    Failed,
    Undone,
}

/// A GDT a copy can be added to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdtChoice {
    pub label: String,
    /// None: a new file (the helper makes `stock_<name>.gdt`).
    pub path: Option<PathBuf>,
    pub detail: String,
}

pub struct CloneDialog {
    stock: Entity<Stock>,
    record: RecordId,
    origin: StockOrigin,
    subtitle: String,
    bo3: Option<PathBuf>,
    targets: Vec<CloneTarget>,
    target_at: Option<usize>,
    target_field: Entity<ChoiceField>,
    gdts: Vec<GdtChoice>,
    gdt_matches: Vec<usize>,
    gdt_at: usize,
    gdt_list: Entity<PickList>,
    keep_chosen: bool,
    prefix: Entity<TextInput>,
    plan: Option<Plan>,
    planned_once: bool,
    clear_camo: bool,
    open: HashSet<usize>,
    scroll: UniformListScrollHandle,
    stage: Stage,
    /// The footer's red line.
    error: Option<SharedString>,
    progress_text: String,
    progress: Option<f32>,
    progress_pump: Option<Task<()>>,
    result: Option<StockExtractResult>,
    result_title: String,
    result_detail: String,
    zone_lines: String,
    result_notes: Vec<String>,
    after_text: String,
    can_undo: bool,
    failed_manifest: Option<String>,
    planning: Option<Job>,
    replan: Option<Task<()>>,
    running: Option<Job>,
    undoing: Option<Job>,
    gdtdb: Option<Job>,
    _subs: Vec<Subscription>,
}

/// The GDTs a copy can be added to: a new file first, then every GDT file under `source_data`.
fn gdt_choices(document: &Document, asset_name: &str) -> Vec<GdtChoice> {
    let bare = asset_name.split_once('/').filter(|(head, _)| !head.is_empty()).map_or(asset_name, |(_, tail)| tail);
    let mut choices = vec![GdtChoice { label: format!("New file: stock_{bare}.gdt"), path: None, detail: "source_data".to_owned() }];
    let mut files: Vec<GdtChoice> = document
        .store
        .gdts()
        .filter(|(_, g)| g.path().is_some() && g.name().to_lowercase().starts_with("source_data/"))
        .map(|(_, g)| GdtChoice {
            label: format!("{}.gdt", short_gdt(g.name())),
            path: g.path().map(Into::into),
            detail: gdt_folder(g.name()).to_owned(),
        })
        .collect();
    files.sort_by_key(|f| f.label.to_uppercase());
    choices.extend(files);
    choices
}

impl CloneDialog {
    #[allow(clippy::too_many_arguments, reason = "everything the dialog starts from")]
    fn new(
        stock: Entity<Stock>,
        record: RecordId,
        gdts: Vec<GdtChoice>,
        mut origin: StockOrigin,
        bo3: Option<PathBuf>,
        targets: Vec<CloneTarget>,
        preselected: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let db = stock.read(cx).library.db();
        let header = StockHeader::build(&origin, db.as_deref(), false);
        let subtitle = if header.always_loaded {
            format!("always loaded ({}.ff)", header.zone)
        } else if origin.zones.len() == 1 {
            format!("only shipped in {}.ff", origin.zone())
        } else {
            format!("shipped in {} zones, first {}.ff", origin.zones.len(), origin.zone())
        };
        // The deps are read again against the picked target: what the tab read is for the Uses list.
        origin.deps = None;
        let target_at = preselected.or(if targets.is_empty() { None } else { Some(0) });
        let options = targets.iter().map(|t| ChoiceOption::labelled(t.argument.clone(), t.label())).collect();
        let target_field = cx.new(|cx| ChoiceField::new("Map or mod to copy into", options, target_at, window, cx));
        let gdt_matches: Vec<usize> = (0..gdts.len()).collect();
        let items = Self::gdt_items(&gdts, &gdt_matches);
        let gdt_list = cx.new(|cx| {
            let mut list = PickList::new("GDT to add the copy to", "Search GDTs", window, cx);
            list.set_items(items, Some(0), cx);
            list
        });
        let prefix = cx.new(|cx| text_input("Prefix, e.g. zm_guns_", window, cx));
        let subs = vec![
            cx.subscribe_in(&target_field, window, |this: &mut Self, _, ChoiceEvent::Pick(i), window, cx| {
                this.target_at = Some(*i);
                this.replan(false, window, cx);
            }),
            cx.subscribe_in(&gdt_list, window, |this: &mut Self, list, event: &PickListEvent, window, cx| {
                match event {
                    PickListEvent::Query(text) => this.filter_gdts(text, list, cx),
                    PickListEvent::Picked(i) => this.gdt_at = this.gdt_matches.get(*i).copied().unwrap_or(0),
                }
                window.refresh();
            }),
            cx.subscribe_in(&prefix, window, |this: &mut Self, _, event: &TextInputEvent, window, cx| {
                if matches!(event, TextInputEvent::Change) {
                    if !this.keep_chosen {
                        this.replan(true, window, cx);
                    }
                    window.refresh();
                }
            }),
        ];
        let mut dialog = CloneDialog {
            stock,
            record,
            origin,
            subtitle,
            bo3,
            targets,
            target_at,
            target_field,
            gdts,
            gdt_matches,
            gdt_at: 0,
            gdt_list,
            keep_chosen: true,
            prefix,
            plan: None,
            planned_once: false,
            clear_camo: false,
            open: HashSet::new(),
            scroll: UniformListScrollHandle::new(),
            stage: Stage::Planning,
            error: None,
            progress_text: String::new(),
            progress: None,
            progress_pump: None,
            result: None,
            result_title: String::new(),
            result_detail: String::new(),
            zone_lines: String::new(),
            result_notes: Vec::new(),
            after_text: String::new(),
            can_undo: false,
            failed_manifest: None,
            planning: None,
            replan: None,
            running: None,
            undoing: None,
            gdtdb: None,
            _subs: subs,
        };
        if dialog.target_at.is_none() {
            dialog.stage = Stage::Failed;
            dialog.error = Some(
                "There is no map or mod to copy into. Create one first: a local copy goes into a map or mod's zone.".into(),
            );
        } else {
            dialog.replan(false, window, cx);
        }
        dialog
    }

    fn gdt_items(gdts: &[GdtChoice], matches: &[usize]) -> Vec<PickItem> {
        matches
            .iter()
            .map(|&i| PickItem {
                title: gdts[i].label.clone().into(),
                folder: gdts[i].detail.clone().into(),
                detail: SharedString::default(),
                label: gdts[i].label.clone().into(),
            })
            .collect()
    }

    fn filter_gdts(&mut self, text: &str, list: &Entity<PickList>, cx: &mut Context<Self>) {
        let q = text.trim().to_lowercase();
        self.gdt_matches =
            (0..self.gdts.len()).filter(|&i| q.is_empty() || self.gdts[i].label.to_lowercase().contains(&q)).collect();
        if !self.gdt_matches.contains(&self.gdt_at) {
            self.gdt_at = self.gdt_matches.first().copied().unwrap_or(0);
        }
        let items = Self::gdt_items(&self.gdts, &self.gdt_matches);
        let at = self.gdt_matches.iter().position(|m| *m == self.gdt_at);
        list.update(cx, |l, cx| {
            l.set_empty_text(format!("No GDT is named like “{}”.", text.trim()));
            l.set_items(items, at, cx);
        });
    }

    fn target(&self) -> Option<&CloneTarget> {
        self.target_at.and_then(|i| self.targets.get(i))
    }

    fn prefix_text(&self, cx: &App) -> String {
        self.prefix.read(cx).value().trim().to_owned()
    }

    fn name_valid(&self, cx: &App) -> bool {
        if self.keep_chosen {
            self.plan.as_ref().is_none_or(|p| p.keep_allowed)
        } else {
            plan::prefix_valid(&self.prefix_text(cx))
        }
    }

    fn can_create(&self, cx: &App) -> bool {
        self.stage == Stage::Ready
            && self.plan.as_ref().is_some_and(|p| p.copies > 0)
            && !self.gdts.is_empty()
            && self.name_valid(cx)
    }

    /// Asks the helper for the dependencies against the picked target (delayed while a prefix is being typed).
    fn replan(&mut self, delayed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target().cloned() else { return };
        if matches!(self.stage, Stage::Running | Stage::Done | Stage::Undone) {
            return;
        }
        self.stage = Stage::Planning;
        self.error = None;
        self.planning = None;
        let library = self.stock.read(cx).library.clone();
        let keep = self.keep_chosen;
        let prefix = self.prefix_text(cx);
        let (engine, name) = (self.origin.engine_type.clone(), self.origin.name.clone());
        let start = cx.spawn_in(window, async move |this, cx| {
            if delayed {
                cx.background_executor().timer(std::time::Duration::from_millis(450)).await;
            }
            this.update_in(cx, |this, window, cx| {
                this.planning = Some(spawn_call_in(
                    window,
                    cx,
                    move |cancel| {
                        // Keeping the name: the helper proposes names (keeps where it can). A new name: every copy gets the prefix.
                        let request = DepsRequest {
                            asset_type: engine,
                            name,
                            map: target.argument,
                            zone: None,
                            prefix: (!keep && !prefix.is_empty()).then_some(prefix),
                            rename_all: !keep,
                            carry: false,
                        };
                        library.deps(&request, cancel)
                    },
                    |this: &mut Self, answer: Result<StockDeps, StockError>, window, cx| {
                        match answer {
                            Ok(deps) => this.apply_plan(&deps, window, cx),
                            Err(StockError::Cancelled) => {}
                            Err(error) => {
                                this.plan = None;
                                this.error = Some(error.to_string().into());
                                this.stage = Stage::Failed;
                            }
                        }
                        window.refresh();
                    },
                ));
            })
            .ok();
        });
        self.replan = Some(start);
        window.refresh();
    }

    fn apply_plan(&mut self, deps: &StockDeps, window: &mut Window, cx: &mut Context<Self>) {
        let plan = plan::plan(deps, &self.origin);
        if !self.planned_once {
            self.planned_once = true;
            let prefix = deps.prefix.clone();
            self.prefix.update(cx, |input, cx| input.set_value(prefix, window, cx));
            if !plan.keep_allowed {
                self.keep_chosen = false;
            }
        }
        self.open = plan::initially_open(&plan.rows);
        self.plan = Some(plan);
        self.stage = Stage::Ready;
    }

    fn toggle_group(&mut self, top: usize, window: &mut Window) {
        if !self.open.remove(&top) {
            self.open.insert(top);
        }
        window.refresh();
    }

    fn pick_name(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        if keep == self.keep_chosen || self.stage == Stage::Running {
            return;
        }
        if keep && self.plan.as_ref().is_some_and(|p| !p.keep_allowed) {
            return;
        }
        self.keep_chosen = keep;
        self.replan(false, window, cx);
    }

    // ── Making the copy ──────────────────────────────────────────────────────

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_create(cx) {
            return;
        }
        let Some(target) = self.target().cloned() else { return };
        self.stage = Stage::Running;
        self.error = None;
        self.can_undo = false;
        self.failed_manifest = None;
        self.progress_text = "Starting…".to_owned();
        self.progress = None;
        let request = StockExtractRequest {
            asset_type: self.origin.engine_type.clone(),
            name: self.origin.name.clone(),
            map: target.argument.clone(),
            gdt: self.gdts.get(self.gdt_at).and_then(|g| g.path.as_ref()).map(|p| p.to_string_lossy().into_owned()),
            zone: None,
            prefix: (!self.keep_chosen).then(|| self.prefix_text(cx)),
            keep_name: self.keep_chosen,
            rename_all: !self.keep_chosen,
            clear_camo: self.plan.as_ref().is_some_and(|p| p.has_camo) && self.clear_camo,
            dry_run: false,
        };
        let library = self.stock.read(cx).library.clone();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<StockProgress>();
        let handler: ap_stock::ProgressHandler = Arc::new(move |p| {
            tx.unbounded_send(p).ok();
        });
        // The helper's steps arrive on its reader thread; they are shown on this one.
        self.progress_pump = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(p) = rx.next().await {
                let alive = this.update_in(cx, |this, window, cx| {
                    this.progress_text =
                        if p.total > 0 { format!("{} ({} of {})", p.what, p.done, p.total) } else { p.what.clone() };
                    this.progress = (p.total > 0).then(|| p.done as f32 / p.total as f32);
                    window.refresh();
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
        self.running = Some(spawn_call_in(
            window,
            cx,
            move |cancel| library.extract(&request, Some(handler), cancel),
            move |this: &mut Self, answer: Result<StockExtractResult, StockError>, window, cx| {
                match answer {
                    Ok(result) => this.finished(result, &target, window, cx),
                    Err(error) => {
                        // A copy that failed part way may have written files (and the GDT): the helper says where its manifest is.
                        this.failed_manifest = error.manifest().map(str::to_owned);
                        this.error = Some(plan::failure(&error.to_string(), this.failed_manifest.is_some()).into());
                        this.stage = Stage::Ready;
                    }
                }
                window.refresh();
            },
        ));
        window.refresh();
    }

    fn finished(&mut self, result: StockExtractResult, target: &CloneTarget, window: &mut Window, cx: &mut Context<Self>) {
        let assets = result.entries;
        self.result_title = format!("Created {} local asset{}", ap_model::query::group_thousands(assets), plural(assets));
        let mut by_kind: Vec<(String, usize)> = Vec::new();
        for f in &result.files {
            match by_kind.iter_mut().find(|(k, _)| *k == f.kind) {
                Some((_, n)) => *n += 1,
                None => by_kind.push((f.kind.clone(), 1)),
            }
        }
        by_kind.sort_by_key(|k| std::cmp::Reverse(k.1));
        let gdt_name = result.gdt.rsplit(['/', '\\']).next().unwrap_or_default().to_owned();
        let wrote: Vec<String> = by_kind.iter().map(|(k, n)| format!("{n} {}", kind_word(k, *n))).collect();
        self.result_detail = format!(
            "{}{}",
            if gdt_name.is_empty() { String::new() } else { format!("Entries are in {gdt_name}. ") },
            if wrote.is_empty() { String::new() } else { format!("Wrote {}.", wrote.join(", ")) }
        );
        self.zone_lines = result.zone.join("\n");
        let mut notes = Vec::new();
        if !result.renames.is_empty() {
            notes.push(format!(
                "{} renamed, for example {} → {}.",
                result.renames.len(),
                result.renames[0].from,
                result.renames[0].to
            ));
        }
        for s in result.skipped.iter().take(4) {
            notes.push(format!("Not copied: {} {} ({}).", s.type_, s.name, s.why));
        }
        if result.skipped.len() > 4 {
            notes.push(format!("…and {} more not copied.", result.skipped.len() - 4));
        }
        for s in result.unresolved.iter().take(3) {
            notes.push(format!("Not found: {} {} ({}).", s.type_, s.name, s.why));
        }
        notes.extend(result.notes.iter().take(3).cloned());
        self.result_notes = notes;
        self.can_undo = result.manifest.as_deref().is_some_and(|m| !m.is_empty());
        self.after_text.clear();
        self.stage = Stage::Done;
        let (key, name) = (target.key(), target.name.clone());
        let (count, from) = (assets, result.name.clone());
        self.result = Some(result);
        if let Some(settings) = crate::persist::settings::get(cx) {
            settings.update(cx, |s, _| s.save_now(move |u| u.clone_target = Some(key)));
        }
        self.say(format!("Created {} local asset{} from {from} in {name}", ap_model::query::group_thousands(count), plural(count)), cx);
        self.update_gdtdb("Created", window, cx);
    }

    /// A line for the status bar, through the workbench that opened the dialog.
    fn say(&self, text: String, cx: &mut Context<Self>) {
        cx.emit(Said(text));
    }

    /// `gdtdb /update`: the linker reads gdt.db, which only its own update refreshes.
    fn update_gdtdb(&mut self, verb: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.after_text = "Updating gdt.db so the linker sees the change…".to_owned();
        let bo3 = self.bo3.clone();
        self.gdtdb = Some(spawn_call_in(
            window,
            cx,
            move |_| run_gdtdb_update(bo3.as_deref(), UPDATE_TIMEOUT),
            move |this: &mut Self, update: GdtDbUpdate, window, _cx| {
                this.after_text = match (update.ok, verb) {
                    (true, "Undone") => "Undone. gdt.db is up to date.".to_owned(),
                    (true, _) => format!("{verb}. gdt.db is up to date; add the zone lines to your zone file and link."),
                    (false, _) => update.message,
                };
                window.refresh();
            },
        ));
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let manifest = self
            .result
            .as_ref()
            .and_then(|r| r.manifest.clone())
            .filter(|m| !m.is_empty())
            .filter(|_| self.can_undo);
        if let Some(manifest) = manifest {
            self.can_undo = false;
            self.undo_manifest(manifest, window, cx);
        }
    }

    fn undo_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(manifest) = self.failed_manifest.take() {
            self.error = None;
            self.undo_manifest(manifest, window, cx);
        }
    }

    fn undo_manifest(&mut self, manifest: String, window: &mut Window, cx: &mut Context<Self>) {
        self.after_text = "Undoing…".to_owned();
        let library = self.stock.read(cx).library.clone();
        let again = manifest.clone();
        self.undoing = Some(spawn_call_in(
            window,
            cx,
            move |cancel| library.undo(&manifest, cancel),
            move |this: &mut Self, answer: Result<StockUndoResult, StockError>, window, cx| {
                match answer {
                    Ok(undone) => {
                        this.result_title = format!(
                            "Undone: {} file{} removed{}",
                            undone.deleted,
                            plural(undone.deleted),
                            if undone.restored > 0 { format!(", {} restored", undone.restored) } else { String::new() }
                        );
                        this.result_detail = if undone.kept_changed.is_empty() {
                            "Everything the copy wrote is gone.".to_owned()
                        } else {
                            format!(
                                "{} file{} changed since and kept: {}.",
                                undone.kept_changed.len(),
                                if undone.kept_changed.len() == 1 { " was" } else { "s were" },
                                undone.kept_changed.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
                            )
                        };
                        this.zone_lines.clear();
                        this.result_notes.clear();
                        this.stage = Stage::Undone;
                        this.say(format!("Undid the local copy of {}", this.origin.name), cx);
                        this.update_gdtdb("Undone", window, cx);
                    }
                    Err(error) => {
                        this.after_text = format!("Undo failed: {error}");
                        if this.stage == Stage::Done {
                            this.can_undo = true;
                        } else {
                            // the undo of a failed copy failed: keep offering it
                            this.failed_manifest = Some(again);
                            this.error = Some(this.after_text.clone().into());
                        }
                    }
                }
                window.refresh();
            },
        ));
    }

    fn copy_zone_lines(&self, cx: &mut Context<Self>) {
        if !self.zone_lines.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.zone_lines.clone()));
        }
    }
}

/// A line the dialog wants in the window's status bar.
pub struct Said(pub String);

impl EventEmitter<Said> for CloneDialog {}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// What a kind of written file is called, counted ("1 model export", "3 textures").
fn kind_word(kind: &str, count: usize) -> String {
    let one = match kind {
        "image" => "texture",
        "dds" => "DDS file",
        "export" => "model export",
        "xmodel_bin" => "model bin",
        "accu" => "accuracy graph",
        "gdt" => "GDT file",
        other => return other.to_owned(),
    };
    if count == 1 { one.to_owned() } else { format!("{one}s") }
}

// ── Drawing ──────────────────────────────────────────────────────────────

impl CloneDialog {
    fn legend() -> impl IntoElement {
        hstack()
            .gap(Space::S2)
            .child(Badge::new("Copy, editable").intent(Intent::Accent))
            .child(Badge::new("Use shipped").intent(Intent::Positive))
            .child(Badge::new("Rebuilt by linker").intent(Intent::Caution))
    }

    fn options(&self, entity: &Entity<Self>, cx: &App) -> impl IntoElement + use<> {
        let keep_label = format!("Keep {}", self.origin.name);
        let picked = entity.clone();
        let name_pick = Segmented::new(
            "clone-name",
            "Name",
            vec![keep_label.into(), "New name, applied to every copied asset".into()],
            usize::from(!self.keep_chosen),
        )
        .on_pick(move |i, window, cx| picked.update(cx, |s, cx| s.pick_name(i == 0, window, cx)));
        let plan = self.plan.as_ref();
        let note = plan.map(|p| {
            let mut line = p.name_note.clone();
            if self.keep_chosen && !p.keep_suffix.is_empty() {
                line = format!("{} {line}", p.keep_suffix).trim().to_owned();
            }
            line
        });
        let mut name_field = Field::new(
            "Name",
            vstack().gap(Space::S2).child(name_pick).children((!self.keep_chosen).then(|| TextField::new(&self.prefix).mono())),
        );
        if let Some(note) = note.filter(|n| !n.is_empty()) {
            name_field = name_field.hint(note);
        }
        let left = vstack().gap(Space::S3).child(Field::new("Copy into", self.target_field.clone())).child(name_field);
        let mut right = vstack().gap(Space::S3).child(Field::new("Add to GDT", self.gdt_list.clone()));
        if let Some(plan) = plan {
            if !plan.source_folders.is_empty() {
                right = right.child(
                    Field::new(
                        "Source files go to",
                        vstack().gap(Space::S1).children(
                            plan.source_folders
                                .iter()
                                .map(|f| text(Text::MonoSmall, f.clone()).fg(Fg::Muted).truncate().tooltip(f.clone())),
                        ),
                    ),
                );
            }
            if plan.has_camo {
                let this = entity.clone();
                right = right.child(
                    Checkbox::new("clone-clear-camo", "Leave the camo out (a camo the map doesn't define can't be used)", self.clear_camo)
                        .on_toggle(move |on, window, cx| {
                            this.update(cx, |s, cx| {
                                s.clear_camo = on;
                                s.replan(false, window, cx);
                            });
                        }),
                );
            }
        }
        let _ = cx;
        hstack().gap(Space::S6).align(Align::Start).child(vstack().grow().child(left)).child(vstack().grow().child(right))
    }

    fn use_directly(&self, entity: &Entity<Self>, cx: &App) -> impl IntoElement + use<> {
        let stock = self.stock.read(cx);
        let ok = stock.use_ok();
        let status = stock.library.status();
        let note = if ok {
            "Or skip the copy: name it in your map and Dragon takes it from the game's files when you build.".to_owned()
        } else if status.known {
            format!("Use directly isn't available: {}", status.use_directly.note())
        } else {
            format!(
                "Use directly isn't available: {}",
                if status.use_directly.reason.is_empty() {
                    "Apex hasn't heard from the Stock Library helper about this install yet.".to_owned()
                } else {
                    status.use_directly.note()
                }
            )
        };
        let this = entity.clone();
        let mut button = Button::new("clone-use-directly", "Use directly").size(ControlSize::Compact).kind(ButtonKind::Secondary);
        button = if ok {
            button.on_click(move |_, window, cx| {
                let id = this.read(cx).record;
                titanium::overlay::close_dialog(window, cx);
                this.update(cx, |_, cx| cx.emit(UseDirectly(id)));
            })
        } else {
            button.disabled(note.clone())
        };
        hstack()
            .gap(Space::S3)
            .align(Align::Center)
            .child(vstack().grow().child(text(Text::Caption, note).fg(Fg::Subtle)))
            .child(button)
    }

    fn tree(&self, entity: &Entity<Self>) -> AnyElement {
        let Some(plan) = &self.plan else { return vstack().into_any_element() };
        let rows: Vec<(usize, DepRow)> = {
            let mut out = Vec::new();
            for (i, top) in plan.rows.iter().enumerate() {
                out.push((i, top.row.clone()));
                if top.row.is_group && self.open.contains(&i) {
                    out.extend(top.members.iter().map(|m| (usize::MAX, m.clone())));
                }
            }
            out
        };
        let open = self.open.clone();
        let this = entity.clone();
        VirtualList::new("clone-rows", rows.len(), &self.scroll, move |range, _, _| {
            range
                .map(|n| {
                    let (top, row) = &rows[n];
                    let mark = if row.is_group { if open.contains(top) { "▾ " } else { "▸ " } } else { "" };
                    let indent = "    ".repeat(usize::from(row.level.saturating_sub(1)));
                    let intent = match row.class {
                        ap_stock::StockClass::Copy => Some(Intent::Accent),
                        ap_stock::StockClass::UseShipped | ap_stock::StockClass::Local => Some(Intent::Positive),
                        ap_stock::StockClass::Rebuilt => Some(Intent::Caution),
                        _ => Some(Intent::Danger).filter(|_| {
                            matches!(row.class, ap_stock::StockClass::Unsupported | ap_stock::StockClass::Missing)
                        }),
                    };
                    let mut badge = Badge::new(row.action);
                    if let Some(i) = intent {
                        badge = badge.intent(i);
                    }
                    let mut item = ListRow::new(("clone-row", n), format!("{indent}{mark}{}", row.name))
                        .mono()
                        .detail(row.meta.clone())
                        .trailing(text(Text::MonoSmall, row.zone.clone()).fg(Fg::Muted))
                        .trailing(badge);
                    if row.is_group {
                        let (this, top) = (this.clone(), *top);
                        item = item.on_click(move |window, cx| this.update(cx, |s, _| s.toggle_group(top, window)));
                    }
                    item.into_any_element()
                })
                .collect()
        })
        .height(ListHeight::Medium)
        .row_height(RowHeight::Double)
        .label("What comes with the copy")
        .into_any_element()
    }

    fn plan_body(&self, entity: &Entity<Self>, cx: &App) -> AnyElement {
        let mut body = vstack().gap(Space::S3);
        body = body.child(self.use_directly(entity, cx)).child(self.options(entity, cx));
        body = body.child(
            hstack()
                .gap(Space::S3)
                .align(Align::Center)
                .child(text(Text::BodyStrong, "What comes with it"))
                .child(text(Text::Caption, self.plan.as_ref().map(|p| p.count_text.clone()).unwrap_or_default()).fg(Fg::Subtle))
                .child(spacer())
                .child(Self::legend()),
        );
        match self.stage {
            Stage::Planning => {
                body = body.child(
                    vstack()
                        .gap(Space::S2)
                        .align(Align::Center)
                        .pad(Space::S6)
                        .child(ProgressLine::new(None))
                        .child(text(Text::Body, "Reading dependencies from the game's files…").fg(Fg::Muted)),
                );
            }
            _ => {
                body = body.child(self.tree(entity));
                if let Some(plan) = self.plan.as_ref().filter(|p| !p.notes.is_empty()) {
                    body = body.child(
                        panel(Surface::Sunken)
                            .border(Border::Default)
                            .radius(Radius::Md)
                            .pad(Space::S3)
                            .child(text(Text::Caption, plan.notes.join("\n")).fg(Fg::Muted)),
                    );
                }
            }
        }
        body.into_any_element()
    }

    fn result_body(&self, entity: &Entity<Self>) -> AnyElement {
        let mut body = vstack()
            .gap(Space::S3)
            .child(text(Text::Subhead, self.result_title.clone()))
            .child(text(Text::Body, self.result_detail.clone()).fg(Fg::Muted));
        if !self.zone_lines.is_empty() {
            let this = entity.clone();
            body = body
                .child(
                    hstack()
                        .gap(Space::S2)
                        .align(Align::Center)
                        .child(text(Text::Caption, "Add these lines to your zone file").fg(Fg::Muted))
                        .child(spacer())
                        .child(
                            Button::new("clone-copy-lines", "Copy")
                                .kind(ButtonKind::Link)
                                .size(ControlSize::Compact)
                                .tooltip("Copy the zone lines")
                                .on_click(move |_, _, cx| this.update(cx, |s, cx| s.copy_zone_lines(cx))),
                        ),
                )
                .child(
                    panel(Surface::Sunken)
                        .border(Border::Default)
                        .radius(Radius::Md)
                        .pad(Space::S3)
                        .child(text(Text::Mono, self.zone_lines.clone())),
                );
        }
        if !self.result_notes.is_empty() {
            body = body.child(text(Text::Caption, self.result_notes.join("\n")).fg(Fg::Muted));
        }
        body.child(text(Text::Caption, self.after_text.clone()).fg(Fg::Subtle)).into_any_element()
    }
}

/// The dialog asked to be closed for Use in map instead.
pub struct UseDirectly(pub RecordId);

impl EventEmitter<UseDirectly> for CloneDialog {}

// ── The workbench opens it ───────────────────────────────────────────────

impl Workbench {
    /// Create local copy for the stock asset `id`; `map` (a name from a link) is the target it starts on. Without the
    /// helper there is nothing to read the game's files with, so the helper panel opens instead.
    pub(crate) fn open_clone(&mut self, id: RecordId, map: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(document), Some(stock)) = (self.document.clone(), self.stock_ui.stock.clone()) else { return };
        if titanium::overlay::is_dialog_open(window, cx) {
            return;
        }
        let Some(origin) = document.read(cx).stock_origins.get(&id).cloned() else { return };
        if !stock.read(cx).can_ask() {
            super::helper_panel::open(window, cx);
            return;
        }
        let bo3 = stock.read(cx).bo3.clone();
        let preferred = crate::persist::settings::snapshot(cx).clone_target.clone();
        let (bo3_for_scan, preferred_for_scan) = (bo3.clone(), preferred);
        let scan = cx.guarded_spawn(move || targets(bo3_for_scan.as_deref(), preferred_for_scan.as_deref()));
        self.stock_ui.opening = Some(cx.spawn_in(window, async move |this, cx| {
            let Some(found) = scan.await else { return };
            this.update_in(cx, |this, window, cx| this.show_clone(id, origin, stock, bo3, found, map, window, cx)).ok();
        }));
    }

    #[allow(clippy::too_many_arguments, reason = "everything the dialog starts from")]
    fn show_clone(
        &mut self,
        id: RecordId,
        origin: StockOrigin,
        stock: Entity<Stock>,
        bo3: Option<PathBuf>,
        found: Vec<CloneTarget>,
        map: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(document) = self.document.clone() else { return };
        if titanium::overlay::is_dialog_open(window, cx) {
            return;
        }
        let preselected = map.as_deref().filter(|m| !m.is_empty()).and_then(|m| {
            found.iter().position(|t| {
                t.name.eq_ignore_ascii_case(m) || t.key().eq_ignore_ascii_case(m) || t.argument.eq_ignore_ascii_case(m)
            })
        });
        if let Some(m) = map.as_deref().filter(|m| !m.is_empty() && preselected.is_none()) {
            self.set_note(format!("There is no map or mod named {m} to copy into: pick one in the dialog.").into(), cx);
        }
        let gdts = gdt_choices(document.read(cx), &origin.name);
        let dialog = cx.new(|cx| {
            CloneDialog::new(stock, id, gdts, origin, bo3, found, preselected, window, cx)
        });
        let bench = cx.entity();
        let said = bench.clone();
        let sub_say = cx.subscribe(&dialog, move |this: &mut Self, _, Said(text): &Said, cx| this.set_note(text.clone().into(), cx));
        let sub_use = cx.subscribe_in(&dialog, window, move |this: &mut Self, _, UseDirectly(id): &UseDirectly, window, cx| {
            this.open_use_in_map(*id, window, cx);
        });
        self.stock_ui.dialog_subs = vec![sub_say, sub_use];
        let _ = said;
        let state = dialog.clone();
        let back = bench.clone();
        titanium::overlay::open_dialog(window, cx, move |_, cx| {
            let s = state.read(cx);
            let running = s.stage == Stage::Running;
            let shown_result = matches!(s.stage, Stage::Done | Stage::Undone);
            let body = match s.stage {
                Stage::Done | Stage::Undone => s.result_body(&state),
                Stage::Failed => vstack()
                    .gap(Space::S2)
                    .pad_y(Space::S4)
                    .child(text(Text::Subhead, "Can't make a copy yet"))
                    .child(text(Text::Body, s.error.clone().unwrap_or_default()).intent(Intent::Danger))
                    .into_any_element(),
                _ => s.plan_body(&state, cx),
            };
            let label = s.plan.as_ref().map_or_else(|| "Create local copy".to_owned(), |p| p.create_label.clone());
            let go = state.clone();
            let mut spec = if shown_result || s.stage == Stage::Failed {
                DialogSpec::message("Create local copy", body, if s.stage == Stage::Failed { "Close" } else { "Done" })
            } else {
                DialogSpec::new("Create local copy", body, Verb::new(label), move |window, cx| {
                    go.update(cx, |s, cx| s.create(window, cx));
                    window.refresh();
                })
                .blocked((!s.can_create(cx)).then(|| {
                    SharedString::from(match s.stage {
                        Stage::Planning => "Still reading what comes with it.",
                        Stage::Running => "The copy is being made.",
                        _ if !s.name_valid(cx) => "Give the copies a prefix of letters, digits and underscores.",
                        _ => "Nothing to copy.",
                    })
                }))
                .busy(running)
            }
            .subtitle(format!("{}  ·  {}  ·  {}", s.origin.name, s.origin.kind(), s.subtitle))
            .width(Width::Wide)
            .guard_close({
                let state = state.clone();
                move |_, cx| state.read(cx).stage != Stage::Running
            });
            if running {
                let line = vstack()
                    .gap(Space::S1)
                    .child(ProgressLine::new(s.progress))
                    .child(text(Text::Caption, s.progress_text.clone()).fg(Fg::Muted).truncate());
                spec = spec.status(line);
            } else if s.stage == Stage::Ready {
                if let Some(p) = &s.plan {
                    spec = spec.status(text(Text::Body, p.summary.clone()).fg(Fg::Muted).truncate().tooltip(p.summary.clone()));
                }
            } else if s.stage == Stage::Planning {
                spec = spec.status(text(Text::Body, "Reading dependencies…").fg(Fg::Muted));
            }
            if s.stage != Stage::Failed {
                spec = spec.error(s.error.clone());
            }
            if s.failed_manifest.is_some() && s.stage == Stage::Ready {
                let undo = state.clone();
                spec = spec.secondary("Undo", move |window, cx| undo.update(cx, |s, cx| s.undo_failed(window, cx)));
            } else if shown_result && s.can_undo {
                let undo = state.clone();
                spec = spec.secondary("Undo", move |window, cx| undo.update(cx, |s, cx| s.undo(window, cx)));
            }
            spec.on_close(crate::dialogs::refocus(&back))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::kind_word;

    #[test]
    fn ap_lib_fix_one_written_file_is_not_plural() {
        assert_eq!(kind_word("export", 1), "model export", "0.4.4 said \"1 model exports\"");
        assert_eq!(kind_word("export", 3), "model exports");
        assert_eq!(kind_word("image", 1), "texture");
        assert_eq!(kind_word("gdt", 1), "GDT file");
        assert_eq!(kind_word("unheard_of", 2), "unheard_of");
    }
}
