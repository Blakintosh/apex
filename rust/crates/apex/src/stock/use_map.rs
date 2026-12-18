//! Use in map (AP-LIB-10): a stock asset used by name with no copy. Dragon takes it, with everything it needs, from the
//! game's own files when the map is built, so what is left to do is naming it: Apex copies the name, or for a weapon
//! adds the zone line (`weapon,<name>`) to the chosen map's zone file, after asking. Create local copy stays one click
//! away (C# `StockUseViewModel`).

use std::path::PathBuf;

use ap_model::record::RecordId;
use ap_stock::zone_file::{append_line, has_line, read_text, zone_file_of};
use ap_stock::{CloneTarget, DepsRequest, StockBackend as _, StockClass, StockDeps, StockOrigin};
use titanium::prelude::*;

use super::{Job, Stock, spawn_call_in, targets};
use crate::workbench::Workbench;

/// Where the dialog is with the zone file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UseStage {
    Idle,
    ConfirmingWrite,
    Written,
    AlreadyThere,
    Failed,
}

/// What Dragon does with the asset in a build (the helper's carry walk), in a sentence or two.
pub fn describe(deps: &StockDeps) -> String {
    let count = |class: StockClass| deps.nodes.iter().filter(|n| n.class == class).count();
    let carried = count(StockClass::Carried);
    let local = deps.nodes.iter().filter(|n| n.class == StockClass::Local && n.id != deps.root).count();
    let stubs = count(StockClass::UseShipped);
    let silent = deps.nodes.iter().filter(|n| n.class == StockClass::Unsupported && n.type_ == "SOUND_ALIAS").count();
    let other = deps
        .nodes
        .iter()
        .filter(|n| {
            matches!(n.class, StockClass::Copy | StockClass::Missing)
                || (n.class == StockClass::Unsupported && n.type_ != "SOUND_ALIAS")
        })
        .count();
    let mut out = String::new();
    match deps.root_node().map(|r| r.class) {
        Some(StockClass::Local) => out.push_str("Your map already has its own version of this asset, so that is the one a build uses."),
        Some(StockClass::UseShipped) => out.push_str("The game loads this one itself: the map only names it."),
        _ => {
            out.push_str(&if carried == 1 {
                "Dragon carries 1 asset".to_owned()
            } else {
                format!("Dragon carries {} assets", ap_model::query::group_thousands(carried))
            });
            out.push_str(" from the game's files with it");
            if stubs + local > 0 {
                out.push_str(&format!("; {} more the game already has or your map defines", ap_model::query::group_thousands(stubs + local)));
            }
            out.push('.');
        }
    }
    if silent > 0 {
        out.push_str(&if silent == 1 {
            " 1 sound isn't carried, so it plays without it.".to_owned()
        } else {
            format!(" {} sounds aren't carried, so it plays without them.", ap_model::query::group_thousands(silent))
        });
    }
    if other > 0 {
        out.push_str(&format!(
            " {} asset{} can't be carried: use Create local copy for this one.",
            ap_model::query::group_thousands(other),
            if other == 1 { "" } else { "s" }
        ));
    }
    out
}

/// What the dialog learns about a target off the UI thread.
struct Planned {
    summary: String,
    warnings: Vec<String>,
    zone_file: Option<PathBuf>,
    already: bool,
    zone_error: Option<String>,
}

pub struct UseDialog {
    stock: Entity<Stock>,
    pub record: RecordId,
    origin: StockOrigin,
    bo3: Option<PathBuf>,
    targets: Vec<CloneTarget>,
    target_at: Option<usize>,
    target_field: Entity<ChoiceField>,
    is_weapon: bool,
    subtitle: String,
    intro: String,
    summary: String,
    warnings: Vec<String>,
    zone_file: Option<PathBuf>,
    zone_note: String,
    stage: UseStage,
    error: Option<SharedString>,
    planning: Option<Job>,
    writing: Option<Job>,
    _subs: Vec<Subscription>,
}

/// The dialog wants to say something in the status bar, or to hand over to Create local copy.
pub enum UseEvent {
    Said(String),
    CreateCopy(RecordId),
}

impl EventEmitter<UseEvent> for UseDialog {}

impl UseDialog {
    fn line(&self) -> String {
        format!("weapon,{}", self.origin.name)
    }

    fn zone_name(&self) -> String {
        self.zone_file.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn can_add_line(&self) -> bool {
        self.is_weapon && self.zone_file.is_some() && matches!(self.stage, UseStage::Idle | UseStage::Failed)
    }

    fn target(&self) -> Option<CloneTarget> {
        self.target_at.and_then(|i| self.targets.get(i)).cloned()
    }

    fn plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target() else {
            self.summary.clear();
            if self.is_weapon {
                self.zone_note = "There is no map or mod to add it to.".to_owned();
            }
            return;
        };
        self.summary = "Reading what it needs…".to_owned();
        self.warnings.clear();
        self.stage = UseStage::Idle;
        self.error = None;
        let library = self.stock.read(cx).library.clone();
        let (engine, name, bo3, line, weapon) =
            (self.origin.engine_type.clone(), self.origin.name.clone(), self.bo3.clone(), self.line(), self.is_weapon);
        self.planning = Some(spawn_call_in(
            window,
            cx,
            move |cancel| {
                let mut warnings: Vec<String> = Vec::new();
                let mut summary = String::new();
                let status = library.refresh_status(Some(&target.name), cancel);
                warnings.extend(status.use_directly.warnings.clone());
                if !status.use_directly.ok {
                    warnings.insert(0, format!("Using it directly isn't available now: {}", status.use_directly.note()));
                }
                let request = DepsRequest { asset_type: engine, name, map: target.argument.clone(), carry: true, ..DepsRequest::default() };
                match library.deps(&request, cancel) {
                    Ok(deps) => summary = describe(&deps),
                    Err(ap_stock::StockError::Cancelled) => {}
                    Err(error) => summary = format!("Couldn't read what it needs: {error}"),
                }
                let zone_file = bo3.as_deref().and_then(|root| zone_file_of(root, &target));
                let (mut already, mut zone_error) = (false, None);
                if weapon && let Some(file) = &zone_file {
                    match read_text(file) {
                        Ok(text) => already = has_line(&text, &line),
                        Err(e) => {
                            zone_error = Some(format!(
                                "Couldn't read {}: {e}",
                                file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                            ));
                        }
                    }
                }
                Planned { summary, warnings, zone_file, already, zone_error }
            },
            |this: &mut Self, planned: Planned, window, _cx| {
                this.summary = planned.summary;
                this.warnings = planned.warnings;
                this.zone_file = planned.zone_file;
                this.zone_note.clear();
                if this.is_weapon {
                    let target_name = this.target().map(|t| t.name).unwrap_or_default();
                    if this.target().is_none() {
                        this.zone_note = "There is no map or mod to add it to.".to_owned();
                    } else if this.zone_file.is_none() {
                        this.zone_note = format!("{target_name} has no zone file to add a line to.");
                    } else if let Some(error) = planned.zone_error {
                        this.zone_note = error;
                    } else if planned.already {
                        this.stage = UseStage::AlreadyThere;
                        this.zone_note = format!("{} already has this line.", this.zone_name());
                    }
                }
                window.refresh();
            },
        ));
        window.refresh();
    }

    fn pick_target(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.target_at = Some(index);
        self.plan(window, cx);
    }

    fn copy_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.origin.name.clone()));
        cx.emit(UseEvent::Said(format!(
            "Copied {}. Name it in your map and Dragon carries it from the game's files.",
            self.origin.name
        )));
        titanium::overlay::close_dialog(window, cx);
    }

    fn confirm_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.zone_file.clone().filter(|_| self.stage == UseStage::ConfirmingWrite) else { return };
        let line = self.line();
        self.writing = Some(spawn_call_in(
            window,
            cx,
            move |_| -> Result<bool, String> {
                ap_files::WriteGuard::from_system().check(&file).map_err(|e| e.to_string())?;
                append_line(&file, &line).map_err(|e| format!("Couldn't write the zone file: {e}"))
            },
            |this: &mut Self, answer: Result<bool, String>, window, cx| {
                match answer {
                    Ok(added) => {
                        this.stage = if added { UseStage::Written } else { UseStage::AlreadyThere };
                        this.zone_note = if added {
                            format!("Added {} to {}.", this.line(), this.zone_name())
                        } else {
                            format!("{} already has this line.", this.zone_name())
                        };
                        cx.emit(UseEvent::Said(this.zone_note.clone()));
                    }
                    Err(message) => {
                        this.stage = UseStage::Failed;
                        this.error = Some(message.into());
                    }
                }
                window.refresh();
            },
        ));
    }
}

impl Workbench {
    /// Use in map for the stock asset `id`. When Dragon doesn't carry stock assets here, the same words as the note say
    /// so and Create local copy opens instead.
    pub(crate) fn open_use_in_map(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(document), Some(stock)) = (self.document.clone(), self.stock_ui.stock.clone()) else { return };
        if titanium::overlay::is_dialog_open(window, cx) {
            return;
        }
        let Some(origin) = document.read(cx).stock_origins.get(&id).cloned() else { return };
        if !stock.read(cx).use_ok() {
            let note = stock.read(cx).use_note();
            self.set_note(if note.is_empty() { "Using stock assets directly isn't available yet.".into() } else { note.into() }, cx);
            self.open_clone(id, None, window, cx);
            return;
        }
        let (bo3, preferred) = (stock.read(cx).bo3.clone(), crate::persist::settings::snapshot(cx).clone_target.clone());
        let scan = {
            let bo3 = bo3.clone();
            crate::guard::GuardedSpawn::guarded_spawn(&**cx, move || targets(bo3.as_deref(), preferred.as_deref()))
        };
        self.stock_ui.opening = Some(cx.spawn_in(window, async move |this, cx| {
            let Some(found) = scan.await else { return };
            this.update_in(cx, |this, window, cx| this.show_use(id, origin, stock, bo3, found, window, cx)).ok();
        }));
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines, reason = "everything the dialog starts from, and its one render")]
    fn show_use(
        &mut self,
        id: RecordId,
        origin: StockOrigin,
        stock: Entity<Stock>,
        bo3: Option<PathBuf>,
        found: Vec<CloneTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if titanium::overlay::is_dialog_open(window, cx) {
            return;
        }
        let noun = ap_stock::types::noun(&origin.kind()).to_owned();
        let dialog = cx.new(|cx| {
            let target_at = if found.is_empty() { None } else { Some(0) };
            let options = found.iter().map(|t| ChoiceOption::labelled(t.argument.clone(), t.label())).collect();
            let target_field = cx.new(|cx| {
                let mut f = ChoiceField::new("Map or mod to use it in", options, target_at, window, cx);
                f.set_boxed(true, cx);
                f
            });
            let sub = cx.subscribe_in(&target_field, window, |this: &mut Self2, _, ChoiceEvent::Pick(i), window, cx| {
                this.pick_target(*i, window, cx);
            });
            let subtitle = if origin.zones.len() == 1 {
                format!("only shipped in {}.ff", origin.zone())
            } else {
                format!("shipped in {} zones, first {}.ff", origin.zones.len(), origin.zone())
            };
            let mut d = UseDialog {
                stock,
                record: id,
                is_weapon: origin.kind() == "weapon",
                subtitle,
                intro: format!(
                    "Name this {noun} in your map. Dragon takes it, with everything it needs, from the game's own files when you build. Nothing is copied into your map."
                ),
                summary: "Reading what it needs…".to_owned(),
                origin,
                bo3,
                targets: found,
                target_at,
                target_field,
                warnings: Vec::new(),
                zone_file: None,
                zone_note: String::new(),
                stage: UseStage::Idle,
                error: None,
                planning: None,
                writing: None,
                _subs: vec![sub],
            };
            d.plan(window, cx);
            d
        });
        let events = cx.subscribe_in(&dialog, window, |this: &mut Self, _, event: &UseEvent, window, cx| match event {
            UseEvent::Said(text) => this.set_note(text.clone().into(), cx),
            UseEvent::CreateCopy(id) => this.open_clone(*id, None, window, cx),
        });
        self.stock_ui.dialog_subs = vec![events];
        let bench = cx.entity();
        let state = dialog.clone();
        titanium::overlay::open_dialog(window, cx, move |_, cx| {
            let s = state.read(cx);
            let mut body = vstack()
                .gap(Space::S3)
                .child(text(Text::Body, s.intro.clone()).fg(Fg::Muted))
                .child(Field::new("Map or mod", s.target_field.clone()))
                .child(text(Text::Caption, s.summary.clone()).fg(Fg::Subtle));
            for w in &s.warnings {
                body = body.child(text(Text::Caption, w.clone()).intent(Intent::Caution));
            }
            if s.is_weapon {
                let mut zone = vstack().gap(Space::S2).child(text(Text::Caption, "Zone line").fg(Fg::Muted)).child(
                    panel(Surface::Sunken)
                        .border(Border::Default)
                        .radius(Radius::Sm)
                        .pad(Space::S3)
                        .child(text(Text::Mono, s.line())),
                );
                if !s.zone_note.is_empty() {
                    zone = zone.child(text(Text::Caption, s.zone_note.clone()).fg(Fg::Subtle));
                }
                if s.stage == UseStage::ConfirmingWrite {
                    let (yes, no) = (state.clone(), state.clone());
                    zone = zone.child(
                        panel(Surface::Sunken)
                            .border(Border::Strong)
                            .radius(Radius::Sm)
                            .pad(Space::S3)
                            .gap(Space::S2)
                            .child(text(Text::Body, format!("Add {} to the end of {}?", s.line(), s.zone_file.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default())))
                            .child(
                                hstack()
                                    .gap(Space::S2)
                                    .child(
                                        Button::new("use-confirm", "Add the line")
                                            .kind(ButtonKind::Primary)
                                            .size(ControlSize::Compact)
                                            .on_click(move |_, window, cx| yes.update(cx, |s, cx| s.confirm_add(window, cx))),
                                    )
                                    .child(
                                        Button::new("use-confirm-cancel", "Cancel")
                                            .kind(ButtonKind::Ghost)
                                            .size(ControlSize::Compact)
                                            .on_click(move |_, window, cx| {
                                                no.update(cx, |s, _| s.stage = UseStage::Idle);
                                                window.refresh();
                                            }),
                                    ),
                            ),
                    );
                }
                body = body.child(zone);
            }
            let copy_name = state.clone();
            let instead = state.clone();
            let add = state.clone();
            let mut spec = if s.is_weapon {
                let blocked = if s.can_add_line() {
                    None
                } else {
                    Some(SharedString::from(if s.zone_file.is_none() {
                        "There is no zone file to add the line to."
                    } else if s.stage == UseStage::ConfirmingWrite {
                        "Answer the question above first."
                    } else {
                        "The line is already in the zone file."
                    }))
                };
                DialogSpec::new("Use in map", body, Verb::new("Add to zone file…"), move |window, cx| {
                    add.update(cx, |s, _| {
                        if s.can_add_line() {
                            s.error = None;
                            s.stage = UseStage::ConfirmingWrite;
                        }
                    });
                    window.refresh();
                })
                .blocked(blocked)
                .secondary("Copy name", move |window, cx| copy_name.update(cx, |s, cx| s.copy_name(window, cx)))
            } else {
                DialogSpec::new("Use in map", body, Verb::new("Copy name"), move |window, cx| {
                    copy_name.update(cx, |s, cx| s.copy_name(window, cx));
                })
            }
            .subtitle(format!("{}  ·  {}  ·  {}", s.origin.name, s.origin.kind(), s.subtitle))
            .width(Width::Dialog560)
            .error(s.error.clone());
            spec = spec.status(
                Button::new("use-create-copy", "Create local copy instead…")
                    .kind(ButtonKind::Link)
                    .size(ControlSize::Compact)
                    .on_click(move |_, window, cx| {
                        let id = instead.read(cx).record;
                        titanium::overlay::close_dialog(window, cx);
                        instead.update(cx, |_, cx| cx.emit(UseEvent::CreateCopy(id)));
                    }),
            );
            spec.on_close(crate::dialogs::refocus(&bench))
        });
    }
}

type Self2 = UseDialog;

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn deps(nodes: serde_json::Value) -> StockDeps {
        StockDeps::parse(&json!({"root": 1, "nodes": nodes})).unwrap()
    }

    #[test]
    fn ap_lib_10_dragon_says_how_many_assets_it_carries_and_what_it_leaves() {
        let d = deps(json!([
            {"id": 1, "type": "WEAPON", "name": "w", "class": "carried"},
            {"id": 2, "type": "XMODEL", "name": "m", "class": "carried"},
            {"id": 3, "type": "IMAGE", "name": "i", "class": "use_shipped"},
            {"id": 4, "type": "FX", "name": "f", "class": "local"},
            {"id": 5, "type": "SOUND_ALIAS", "name": "s", "class": "unsupported"},
            {"id": 6, "type": "SOUND_ALIAS", "name": "s2", "class": "unsupported"},
            {"id": 7, "type": "FX", "name": "x", "class": "missing"}
        ]));
        assert_eq!(
            describe(&d),
            "Dragon carries 2 assets from the game's files with it; 2 more the game already has or your map defines. 2 sounds aren't carried, so it plays without them. 1 asset can't be carried: use Create local copy for this one."
        );
    }

    #[test]
    fn ap_lib_10_a_root_the_map_defines_or_the_game_loads_is_only_named() {
        let local = deps(json!([{"id": 1, "type": "WEAPON", "name": "w", "class": "local"}]));
        assert_eq!(describe(&local), "Your map already has its own version of this asset, so that is the one a build uses.");
        let shipped = deps(json!([{"id": 1, "type": "WEAPON", "name": "w", "class": "use_shipped"}]));
        assert_eq!(describe(&shipped), "The game loads this one itself: the map only names it.");
        let one = deps(json!([{"id": 1, "type": "WEAPON", "name": "w", "class": "carried"}]));
        assert_eq!(describe(&one), "Dragon carries 1 asset from the game's files with it.");
    }
}
