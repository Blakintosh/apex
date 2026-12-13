//! An anim preview's setup (docs/rust/animation-pane-proposal.md, "Preview setup"): the camera chip (Auto · First
//! person, Auto · Orbit, or a choice remembered for this tab), and the Viewhands flyout that shows the effective hands,
//! weapon and view gun, where each came from, what was skipped and why, and offers searchable pickers, Use for this
//! preview, Set as default, Reset to Auto and the Preview settings. Nothing here dirties the GDT.
//!
//! The decisions themselves are `ap_render::preview::setup`'s; this is the editor's side: the editor's live view of
//! weapons and anims ([`live_defs`]), the pickers' ranking, and the controls.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use ap_model::store::{AssetStore, is_weapon_type};
use ap_render::preview::setup::{self, CameraDecision, CameraMode, SetupReport, WeaponPick, decide_camera};
use ap_render::preview::weapons::{AnimDef, LiveDefs, WeaponDef, file_key};
use titanium::prelude::*;

use super::Pane;
use crate::commands::Command;
use crate::editor::widgets::suggestions;
use crate::preview::text;

/// The editor's view of weapons and anims for the index (`LiveDefs`): every live weapon and xanim it holds (names and
/// files), and those with session edits, new ones and those deriving from an edited one, with their effective values.
pub fn live_defs(store: &AssetStore) -> LiveDefs {
    let is_vm = |t: &str| is_weapon_type(t) || t.eq_ignore_ascii_case("xanim");
    let mut live = LiveDefs::default();
    let mut edited: Vec<ap_model::record::RecordId> = Vec::new();
    for (id, r) in store.records() {
        if !r.is_live() || r.is_stock() || !is_vm(r.type_name()) {
            continue;
        }
        live.held_names.insert(r.name().to_ascii_lowercase());
        live.held_files.insert(file_key(store.gdt(r.gdt()).file_name()));
        if r.has_session_edits() || r.is_new() {
            edited.push(id);
        }
    }
    edited.extend(store.changed_records().filter(|id| {
        let r = store.record(*id);
        r.is_live() && !r.is_stock()
    }));
    // Derived assets inherit an edit: follow the derivers, as the render overlay does.
    let mut i = 0;
    while i < edited.len() {
        let name = store.record(edited[i]).name().to_owned();
        for d in store.derivers_of(&name) {
            if !edited.contains(d) {
                edited.push(*d);
            }
        }
        i += 1;
    }
    let mut seen = HashSet::new();
    for id in edited {
        let r = store.record(id);
        if !seen.insert(id) || !r.is_live() || !is_vm(r.type_name()) {
            continue;
        }
        let values = store.effective_values(id);
        let file = store.gdt(r.gdt()).file_name().to_owned();
        if r.type_name().eq_ignore_ascii_case("xanim") {
            let v = |k: &str| values.get(k).map_or("", |s| s.trim());
            live.anims.push(AnimDef::new(r.name(), &file, v("model"), v("previewModel")));
        } else if let Some(w) = WeaponDef::from_fields(r.name(), &file, values.iter().map(|(k, v)| (k, v.as_str()))) {
            live.weapons.push(w);
        } else {
            // An edit that cleared gunModel: its disk definition no longer draws anything either.
            live.weapons.push(WeaponDef { name: r.name().to_owned(), file: file_key(&file), vm: setup_none_vm(r.name()), refs: Vec::new() });
        }
    }
    live
}

/// What in the editor's view bears on one anim's setup: weapons naming it, weapons already candidates (or in use),
/// anims on its skeleton, and whether each of those is still held under its name.
fn relevant(live: &LiveDefs, anim: &str, skeleton: &str, weapons: &[String]) -> (Vec<String>, Vec<String>, Vec<bool>) {
    let named = |n: &str| weapons.iter().any(|w| w.eq_ignore_ascii_case(n));
    let mut ws: Vec<String> = live
        .weapons
        .iter()
        .filter(|w| named(&w.name) || w.refs.iter().any(|(_, a)| a.eq_ignore_ascii_case(anim)))
        .map(|w| format!("{w:?}"))
        .collect();
    ws.sort();
    let key = file_key(skeleton);
    let mut anims: Vec<String> =
        live.anims.iter().filter(|a| !key.is_empty() && a.skeleton == key || a.name.eq_ignore_ascii_case(anim)).map(|a| format!("{a:?}")).collect();
    anims.sort();
    let held = weapons.iter().map(|w| live.held_names.contains(&w.to_ascii_lowercase())).collect();
    (ws, anims, held)
}

/// Whether going from `before` to `now` changes what one anim's setup would find: an edit, undo, rename or reload of a
/// weapon naming it or already in play, or of an anim on its skeleton.
pub fn affects(before: &LiveDefs, now: &LiveDefs, anim: &str, skeleton: &str, weapons: &[String]) -> bool {
    relevant(before, anim, skeleton, weapons) != relevant(now, anim, skeleton, weapons)
}

/// A weapon with nothing to draw, standing in for one whose edit cleared its `gunModel`.
fn setup_none_vm(name: &str) -> ap_render::preview::weapons::WeaponViewmodel {
    ap_render::preview::weapons::WeaponViewmodel::from_values(name, "", &|_| String::new(), "")
}

/// The picker's rows: the `known` names matching `typed` first (with why they suit, marked as fitting), then `others`
/// not already listed.
pub fn rank(known: &[(String, String)], others: Vec<RefSuggestion>, typed: Option<&str>) -> Vec<RefSuggestion> {
    let q = typed.map(str::to_lowercase).unwrap_or_default();
    let mut out: Vec<RefSuggestion> =
        known.iter().filter(|(n, _)| q.is_empty() || n.to_lowercase().contains(&q)).map(|(n, why)| RefSuggestion::new(n.clone(), format!("✓ {why}"))).collect();
    let mut seen: HashSet<_> = out.iter().map(|k| k.name.to_ascii_lowercase()).collect();
    for o in others {
        if seen.insert(o.name.to_ascii_lowercase()) {
            out.push(o);
        }
    }
    out
}

/// What the camera does for `mode` before anything is loaded, and after.
pub fn camera(mode: CameraMode, report: Option<&SetupReport>, has_view_tag: bool) -> CameraDecision {
    let mut ev = report.map(|r| r.evidence.clone()).unwrap_or_default();
    ev.has_view_tag = has_view_tag;
    decide_camera(mode, &ev)
}

/// What a committed hands name does: `Ok(None)` back to Auto, `Ok(Some)` an override, `Err` why it can't be used.
pub fn hands_commit(name: &str, is_xmodel: bool) -> Result<Option<String>, String> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    if is_xmodel { Ok(Some(name.to_owned())) } else { Err(format!("{name} isn't an xmodel in the loaded GDTs")) }
}

/// What a committed weapon name does.
pub fn weapon_commit(name: &str, is_weapon: bool) -> Result<WeaponPick, String> {
    let name = name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case("auto") {
        return Ok(WeaponPick::Auto);
    }
    if name.eq_ignore_ascii_case("none") {
        return Ok(WeaponPick::None);
    }
    if is_weapon { Ok(WeaponPick::Weapon(name.to_owned())) } else { Err(format!("{name} isn't a weapon in the loaded GDTs")) }
}

impl Pane {
    /// The editor's view of weapons and anims, kept while the store's revision holds.
    pub(in crate::preview) fn live_view(&mut self, cx: &App) -> Arc<LiveDefs> {
        let store = &self.document.read(cx).store;
        let revision = store.revision();
        match &self.live {
            Some((r, live)) if *r == revision => live.clone(),
            _ => {
                let live = Arc::new(live_defs(store));
                self.live = Some((revision, live.clone()));
                live
            }
        }
    }

    /// The store changed without touching this anim's own values: whether a weapon or sibling anim that bears on its
    /// setup did (then it recomposes).
    pub(in crate::preview) fn setup_affected(&mut self, cx: &App) -> bool {
        let before = self.live.as_ref().map(|(_, l)| l.clone());
        let now = self.live_view(cx);
        let Some(before) = before else { return false };
        if Arc::ptr_eq(&before, &now) {
            return false;
        }
        let store = &self.document.read(cx).store;
        let skeleton = store.effective_values(self.record).get("model").cloned().unwrap_or_default();
        let mut weapons: Vec<String> = self.setup.as_ref().map(|s| s.candidates.iter().map(|(w, _)| w.clone()).collect()).unwrap_or_default();
        if let WeaponPick::Weapon(w) = &self.weapon_pick {
            weapons.push(w.clone());
        }
        if let Some(o) = &self.opener {
            weapons.push(o.clone());
        }
        affects(&before, &now, &self.name, &skeleton, &weapons)
    }

    /// The camera now: this tab's choice against what the last load found.
    pub(in crate::preview) fn camera_decision(&self) -> CameraDecision {
        camera(self.camera_mode, self.setup.as_ref(), self.anim.as_ref().is_some_and(|a| a.has_view_tag))
    }

    pub(in crate::preview) fn set_camera_mode(&mut self, mode: CameraMode, cx: &mut Context<Self>) {
        if self.camera_mode == mode {
            return;
        }
        self.camera_mode = mode;
        self.push_camera(cx);
        cx.notify();
    }

    /// The hands picker committed a name.
    pub(in crate::preview) fn commit_hands(&mut self, name: &str, cx: &mut Context<Self>) {
        let is_xmodel = self.document.read(cx).store.find_typed("xmodel", name.trim()).is_some();
        match hands_commit(name, is_xmodel) {
            Ok(h) => {
                self.hands_problem = None;
                if let Some(h) = &h {
                    self.shared.borrow_mut().session.hands = Some(h.clone());
                }
                if h != self.hands_override {
                    self.hands_override = h;
                    self.reload(cx);
                }
            }
            Err(e) => self.hands_problem = Some(e.into()),
        }
        cx.notify();
    }

    /// The weapon picker committed a name.
    pub(in crate::preview) fn commit_weapon(&mut self, name: &str, cx: &mut Context<Self>) {
        let store = &self.document.read(cx).store;
        let is_weapon = store.all_named(name.trim()).iter().any(|id| is_weapon_type(store.record(*id).type_name()));
        match weapon_commit(name, is_weapon) {
            Ok(pick) => {
                self.weapon_problem = None;
                self.pick_weapon(pick, cx);
            }
            Err(e) => self.weapon_problem = Some(e.into()),
        }
        cx.notify();
    }

    pub(in crate::preview) fn pick_weapon(&mut self, pick: WeaponPick, cx: &mut Context<Self>) {
        if pick != self.weapon_pick {
            self.weapon_pick = pick;
            self.reload(cx);
        }
    }

    /// Reset to Auto: the camera, the hands and the weapon this preview chose go back to what the evidence says.
    pub(in crate::preview) fn reset_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.camera_mode = CameraMode::Auto;
        self.hands_problem = None;
        self.weapon_problem = None;
        self.hands_pick.update(cx, |f, cx| f.set_value("", window, cx));
        self.weapon_field.update(cx, |f, cx| f.set_value("", window, cx));
        let changed = self.hands_override.take().is_some() | (std::mem::take(&mut self.weapon_pick) != WeaponPick::Auto);
        if changed {
            self.reload(cx);
        } else {
            self.push_camera(cx);
        }
        cx.notify();
    }

    /// The viewhands on screen, or the override about to be: what Set as default keeps.
    fn hands_for_default(&self) -> Option<String> {
        self.hands_override.clone().or_else(|| self.setup.as_ref().and_then(|s| s.hands.as_ref().map(|(h, _)| h.clone())))
    }

    /// The hands picker's suggestions: viewhands known to suit this rig first, then every xmodel.
    pub(in crate::preview) fn hands_source(this: WeakEntity<Pane>, document: Entity<crate::document::Document>) -> RefSource {
        Rc::new(move |q, _, cx| {
            let known = this.upgrade().and_then(|p| p.read(cx).setup.as_ref().map(|s| s.compatible_hands.clone())).unwrap_or_default();
            let typed = match &q {
                RefQuery::Typed(t) => Some(t.to_string()),
                RefQuery::All => None,
            };
            let others = suggestions(&document.read(cx).store, "xmodel", &q);
            Task::ready(rank(&known, others, typed.as_deref()))
        })
    }

    /// The weapon picker's suggestions: the candidates for this clip first, then every weapon.
    pub(in crate::preview) fn weapon_source(this: WeakEntity<Pane>, document: Entity<crate::document::Document>) -> RefSource {
        Rc::new(move |q, _, cx| {
            let known = this.upgrade().and_then(|p| p.read(cx).setup.as_ref().map(|s| s.candidates.clone())).unwrap_or_default();
            let typed = match &q {
                RefQuery::Typed(t) => Some(t.to_string()),
                RefQuery::All => None,
            };
            let others = suggestions(&document.read(cx).store, "weapon", &q);
            Task::ready(rank(&known, others, typed.as_deref()))
        })
    }

    /// The camera chip: "Auto · First person" and its menu (Auto, First person, Orbit), with the reason on hover.
    /// Shown whenever an anim preview is, a failed one included, so the setup stays reachable.
    pub(in crate::preview) fn camera_chip(&self, cx: &mut Context<Self>) -> OverlayChip {
        let decision = self.camera_decision();
        let has_tag = self.anim.as_ref().is_some_and(|a| a.has_view_tag);
        let entries = CameraMode::ALL
            .iter()
            .map(|&m| {
                let this = cx.entity();
                let mut item = MenuEntry::item(m.label(), move |_, cx| this.update(cx, |p, cx| p.set_camera_mode(m, cx))).radio(self.camera_mode == m);
                if m == CameraMode::FirstPerson && !has_tag && self.anim.is_some() {
                    item = item.disabled(Some(text::NO_CAMERA_TAG_TIP));
                }
                item
            })
            .collect();
        OverlayChip::new("preview-camera", decision.label()).caret().tooltip(format!("{}\n{}", decision.reason, text::CAMERA_TIP)).menu(entries)
    }

    /// The Viewhands chip: the setup flyout.
    pub(in crate::preview) fn setup_chip(&self, cx: &mut Context<Self>) -> OverlayChip {
        let this = cx.entity();
        let attention = self.setup.as_ref().is_some_and(|s| !s.tie.is_empty() || (s.hands.is_none() && s.evidence.weapon.is_some()));
        let label = if attention { "Viewhands ⚠" } else { "Viewhands" };
        OverlayChip::new("preview-setup", label).caret().tooltip(text::SETUP_TIP).flyout(320., move |_, cx| this.update(cx, |p, cx| p.setup_flyout(cx)))
    }

    #[allow(clippy::too_many_lines, reason = "one flyout, top to bottom")]
    fn setup_flyout(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let report = self.setup.clone();
        let decision = self.camera_decision();
        let fov = self.shared.borrow().session.fov;
        let caption = |s: String| text(Text::Micro, s.clone()).fg(Fg::Subtle).truncate().tooltip(s);
        let heading = |s: &'static str| text(Text::Body, s).fg(Fg::Muted);
        let mut panel = vstack().gap(Space::S1).max_height(ListHeight::Tall).scroll("preview-setup-scroll");

        // Camera: the choice for this tab, and why it shows what it shows.
        let modes: Vec<SharedString> = CameraMode::ALL.iter().map(|m| m.label().into()).collect();
        let chosen = CameraMode::ALL.iter().position(|m| *m == self.camera_mode).unwrap_or(0);
        let pick = cx.entity();
        panel = panel
            .child(heading("Camera"))
            .child(Segmented::new("preview-setup-camera", "Camera", modes, chosen).compact().on_pick(move |i, _, cx| {
                pick.update(cx, |p, cx| p.set_camera_mode(CameraMode::ALL[i.min(2)], cx));
            }))
            .child(caption(decision.reason.clone()));
        let this = cx.entity();
        let set_fov = move |c: SliderChange, _: &mut Window, cx: &mut App| {
            let v = match c {
                SliderChange::Moved(v) | SliderChange::Released(v) => f64::from(v),
            };
            this.update(cx, |p, cx| {
                p.shared.borrow_mut().session.fov = v.round();
                p.push_camera(cx);
                cx.notify();
            });
        };
        panel = panel.child(
            hstack()
                .gap(Space::S1)
                .align(Align::Center)
                .child(text(Text::Micro, "FOV").fg(Fg::Subtle).tooltip(text::FOV_TIP))
                .child(Slider::new("preview-fov", "First-person field of view", 65., 120., 1., fov as f32).large_step(5.).disabled(!decision.first_person).on_change(set_fov))
                .child(text(Text::MonoSmall, format!("{fov:.0}")).fg(Fg::Subtle)),
        );

        // Viewhands: what is drawn, where from, what was skipped.
        panel = panel.child(heading("Viewhands"));
        match report.as_ref().and_then(|r| r.hands.clone()) {
            Some((h, via)) => panel = panel.child(caption(format!("{h} · {via}"))),
            None if report.is_some() => panel = panel.child(text(Text::Micro, text::CHOOSE_VIEWHANDS).intent(Intent::Caution)),
            None => panel = panel.child(caption(text::SETUP_PENDING.into())),
        }
        if let Some(r) = &report {
            for t in r.hands_trail.iter().filter(|t| !matches!(t.outcome, setup::HandsOutcome::Used)) {
                panel = panel.child(caption(format!("{} ({}) {}", t.name, t.via, t.outcome_text())));
            }
        }
        panel = panel.child(self.hands_pick.clone());
        if let Some(e) = &self.hands_problem {
            panel = panel.child(text(Text::Micro, e.clone()).intent(Intent::Danger));
        }
        let (use_it, default_it) = (cx.entity(), cx.entity());
        let field = self.hands_pick.clone();
        let default_name = self.hands_for_default();
        let mut set_default = Button::new("preview-setup-default", "Set as default").size(ControlSize::Compact).tooltip(text::SET_DEFAULT_TIP).on_click(move |_, _, cx| {
            let name = default_it.read(cx).hands_for_default();
            if let (Some(name), Some(s)) = (name, crate::persist::settings::get(cx)) {
                s.update(cx, |s, cx| {
                    s.update(|u| u.default_viewhands = Some(name));
                    cx.notify();
                });
            }
        });
        if default_name.is_none() {
            set_default = set_default.disabled("No viewhands to keep");
        }
        panel = panel.child(
            hstack()
                .gap(Space::S1)
                .child(Button::new("preview-setup-use", "Use for this preview").size(ControlSize::Compact).tooltip(text::USE_HERE_TIP).on_click(move |_, _, cx| {
                    let typed = field.read(cx).typed_text(cx).unwrap_or_else(|| field.read(cx).value().to_string());
                    use_it.update(cx, |p, cx| p.commit_hands(&typed, cx));
                }))
                .child(set_default),
        );

        // Weapon: which one, why, ties and mismatches.
        panel = panel.child(heading("Weapon"));
        match &report {
            Some(r) => {
                panel = panel.child(caption(setup::weapon_line(r))).child(caption(r.weapon_reason.clone()));
                if let Some((g, via)) = &r.gun {
                    panel = panel.child(caption(format!("View gun {g} · {via}")));
                }
                for m in &r.mismatch {
                    panel = panel.child(text(Text::Micro, m.clone()).intent(Intent::Caution).truncate().tooltip(m.clone()));
                }
                for (i, (title, because)) in r.tie.iter().enumerate() {
                    let name = title.split(' ').next().unwrap_or(title).to_owned();
                    let this = cx.entity();
                    panel = panel.child(
                        Button::new(("preview-setup-tie", i), title.clone())
                            .kind(ButtonKind::Link)
                            .tooltip(because.clone())
                            .on_click(move |_, window, cx| this.update(cx, |p, cx| {
                                p.weapon_field.update(cx, |f, cx| f.set_value(name.clone(), window, cx));
                                p.weapon_problem = None;
                                p.pick_weapon(WeaponPick::Weapon(name.clone()), cx);
                            })),
                    );
                }
            }
            None => panel = panel.child(caption(text::SETUP_PENDING.into())),
        }
        panel = panel.child(self.weapon_field.clone());
        if let Some(e) = &self.weapon_problem {
            panel = panel.child(text(Text::Micro, e.clone()).intent(Intent::Danger));
        }
        let none = cx.entity();
        let none_on = self.weapon_pick == WeaponPick::None;
        panel = panel.child(
            Checkbox::new("preview-setup-no-weapon", "No weapon", none_on)
                .on_toggle(move |on, window, cx| none.update(cx, |p, cx| {
                    p.weapon_field.update(cx, |f, cx| f.set_value("", window, cx));
                    p.weapon_problem = None;
                    p.pick_weapon(if on { WeaponPick::None } else { WeaponPick::Auto }, cx);
                })),
        );

        // Back to Auto, and where the default lives.
        let reset = cx.entity();
        let customised = self.camera_mode != CameraMode::Auto || self.hands_override.is_some() || self.weapon_pick != WeaponPick::Auto;
        let mut reset_button = Button::new("preview-setup-reset", "Reset to Auto").size(ControlSize::Compact).tooltip(text::RESET_TIP).on_click(move |_, window, cx| {
            reset.update(cx, |p, cx| p.reset_setup(window, cx));
        });
        if !customised {
            reset_button = reset_button.disabled("Already Auto");
        }
        panel = panel.child(
            hstack()
                .gap(Space::S1)
                .align(Align::Center)
                .child(reset_button)
                .child(spacer())
                .child(Button::new("preview-setup-settings", "Settings → Preview").kind(ButtonKind::Link).on_click(|_, window, cx| {
                    window.dispatch_action(Command::Settings.action(), cx);
                })),
        );
        panel = panel.child(text(Text::Micro, text::SETUP_NOT_GDT).fg(Fg::Subtle));
        panel.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_assets::{derived, id, root, store};

    #[test]
    fn the_live_view_holds_every_name_and_overlays_only_what_changed() {
        let blocks = [
            root("wpn_a", "bulletweapon", &[("gunModel", "gun_a"), ("idleAnim", "vm_idle")]),
            derived("wpn_a_up", "wpn_a", &[]),
            root("vm_idle", "xanim", &[("model", "rig.xmodel_bin")]),
            root("mtl_x", "material", &[]),
        ];
        let mut s = store(&blocks, &[]);
        let quiet = live_defs(&s);
        assert!(quiet.held_names.contains("wpn_a") && quiet.held_names.contains("vm_idle") && quiet.held_names.contains("wpn_a_up"));
        assert!(!quiet.held_names.contains("mtl_x"));
        assert!(quiet.weapons.is_empty() && quiet.anims.is_empty(), "nothing edited: disk is the truth");
        // An unsaved edit on the parent clears the reference: the parent and its deriver carry the effective values.
        let a = id(&s, "wpn_a");
        s.set_value(a, "idleAnim", None, false, ap_model::record::Timestamp(1));
        let live = live_defs(&s);
        let names: Vec<&str> = live.weapons.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(live.weapons.iter().all(|w| w.refs.is_empty()), "the removed reference is gone from both");
        assert!(live.weapons.iter().all(|w| w.vm.gun_model == "gun_a"), "the deriver inherits the gun");
    }

    #[test]
    fn only_changes_bearing_on_the_anim_recompose_it() {
        let w = |name: &str, anim: &str| WeaponDef::from_fields(name, "w.gdt", [("gunModel", "g"), ("idleAnim", anim)]).expect("def");
        let base = LiveDefs { held_names: ["wpn_a".to_owned(), "wpn_b".to_owned()].into(), ..LiveDefs::default() };
        let mut other = base.clone();
        other.weapons.push(w("wpn_z", "vm_elsewhere"));
        assert!(!affects(&base, &other, "vm_idle", "rig.xmodel_bin", &["wpn_a".into()]), "an unrelated weapon edit");
        let mut naming = base.clone();
        naming.weapons.push(w("wpn_new", "VM_IDLE"));
        assert!(affects(&base, &naming, "vm_idle", "rig.xmodel_bin", &[]), "a weapon now names it");
        let mut candidate = base.clone();
        candidate.weapons.push(w("wpn_a", "vm_other"));
        assert!(affects(&base, &candidate, "vm_idle", "rig.xmodel_bin", &["wpn_a".into()]), "a candidate stopped naming it");
        let mut renamed = base.clone();
        renamed.held_names.remove("wpn_a");
        assert!(affects(&base, &renamed, "vm_idle", "rig.xmodel_bin", &["wpn_a".into()]), "a candidate renamed or deleted");
        let mut sibling = base.clone();
        sibling.anims.push(AnimDef::new("vm_fire", "w.gdt", "x\\RIG.xmodel_bin", "hands_c"));
        assert!(affects(&base, &sibling, "vm_idle", "rig.xmodel_bin", &[]), "a sibling on the skeleton changed");
        let mut far = base.clone();
        far.anims.push(AnimDef::new("vm_fire", "w.gdt", "other.xmodel_bin", ""));
        assert!(!affects(&base, &far, "vm_idle", "rig.xmodel_bin", &[]));
    }

    #[test]
    fn the_pickers_rank_what_suits_first_and_list_each_name_once() {
        let known = vec![("hands_b".to_owned(), "previewModel of 2 anims on this skeleton".to_owned())];
        let others = vec![RefSuggestion::new("hands_a", "gdt"), RefSuggestion::new("HANDS_B", "gdt")];
        let rows = rank(&known, others.clone(), None);
        assert_eq!(rows.iter().map(|r| r.name.as_ref()).collect::<Vec<_>>(), ["hands_b", "hands_a"]);
        assert!(rows[0].detail.starts_with('✓'));
        let typed = rank(&known, others, Some("_a"));
        assert_eq!(typed.iter().map(|r| r.name.as_ref()).collect::<Vec<_>>(), ["hands_a", "HANDS_B"], "a known name not matching the text isn't forced in");
    }

    #[test]
    fn committed_names_are_overrides_auto_or_refused() {
        assert_eq!(hands_commit("  ", false), Ok(None));
        assert_eq!(hands_commit(" hands_a ", true), Ok(Some("hands_a".into())));
        assert!(hands_commit("nope", false).is_err());
        assert_eq!(weapon_commit("", false), Ok(WeaponPick::Auto));
        assert_eq!(weapon_commit("None", false), Ok(WeaponPick::None));
        assert_eq!(weapon_commit("wpn_a", true), Ok(WeaponPick::Weapon("wpn_a".into())));
        assert!(weapon_commit("wpn_zz", false).is_err());
    }

    #[test]
    fn the_camera_follows_the_tabs_choice_against_the_evidence() {
        let report = SetupReport { evidence: setup::FpEvidence { weapon: Some(setup::AssocSource::Direct), ..Default::default() }, ..Default::default() };
        assert!(camera(CameraMode::Auto, Some(&report), true).first_person);
        assert!(!camera(CameraMode::Auto, Some(&report), false).first_person, "no tag, no first person");
        assert!(!camera(CameraMode::Auto, None, true).first_person, "nothing loaded yet: Orbit");
        assert!(!camera(CameraMode::Orbit, Some(&report), true).first_person);
        assert!(camera(CameraMode::FirstPerson, None, true).first_person);
    }
}
