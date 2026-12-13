//! Saved / Draft (new in the port): a material's preview as its GDT file holds it (the session's baseline) beside the
//! one with the session's unsaved edits, drawn with the same camera, lighting, shape, zoom and output.
//!
//! The saved version is resolved by the same lookup as every preview: the hub's overlay carries, for each material the
//! session changed (or whose parent it changed), a twin entry under a name no GDT asset uses ([`twin_name`]) whose fields
//! are the saved chain merged. The pane prepares the twin once next to the draft and keeps both prepared models; the
//! toggle only hands the other one to the render thread, whose idle pool keeps the GPU copy, so it is instant and the
//! camera never moves. Nothing is written anywhere: the twin lives in the preview's in-memory overlay alone.

use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ap_gdt::edits::fold_key;
use ap_model::record::RecordId;
use ap_model::store::AssetStore;
use ap_render::assets::PreparedModel;
use ap_render_data::assets::gdt::GdtEntry;
use ap_render::preview::compose::PreviewData;
use ap_render::preview::load::{self, Outcome};
use ap_render::renderer::{PreviewRenderer, SharedStats};
use titanium::actions::FocusHandle;
use titanium::prelude::*;
use viewport::{ViewportHandle, ViewportHost, viewport};

use super::pane::{Pane, View};
use super::subjects::Kind;
use super::text;
use crate::guard::GuardedSpawn as _;

/// What the twin's name adds to the material's: GDT asset names are identifiers, so none ends like this.
const TWIN_TAG: &str = "#apex-saved";

/// The overlay name of `material`'s saved twin.
pub fn twin_name(material: &str) -> String {
    format!("{material}{TWIN_TAG}")
}

/// What the saved version of a pane's asset is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SavedState {
    /// Not a GDT material (another kind, a stock asset, a deleted one): no comparison.
    #[default]
    None,
    /// Made this session and never saved: there is no saved version.
    New,
    /// Saved and drawn alike: nothing to compare.
    Same,
    /// Unsaved changes reach it: the twin to prepare, and a signature of the saved values it holds.
    Differs { twin: String, sig: u64 },
}

impl SavedState {
    pub fn differs(&self) -> bool {
        matches!(self, SavedState::Differs { .. })
    }
}

/// Which version a single view draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Draft,
    Saved,
}

/// One material chain merged (root first, nearer overriding), by folded key, and the first parent the store
/// couldn't resolve (the lookup finds it, already merged, on disk).
#[derive(Debug, PartialEq, Eq)]
struct Chain {
    fields: BTreeMap<String, (String, String)>,
    tail: Option<String>,
    type_name: String,
    source_file: String,
}

/// `id`'s chain as saved (`saved`: each record's baseline and its header as on disk) or as drawn now. `None` for a
/// saved chain whose asset was never saved.
fn chain(store: &AssetStore, id: RecordId, saved: bool) -> Option<Chain> {
    let first = store.record(id);
    if saved && first.is_new() {
        return None;
    }
    let mut layers = Vec::new();
    let mut seen: HashSet<String> = HashSet::from([fold_key(first.name()).into_owned()]);
    let mut cur = id;
    let mut tail = None;
    loop {
        let rec = store.record(cur);
        let values = if saved { rec.baseline().unwrap_or_else(|| store.values(cur)) } else { store.values(cur) };
        layers.push(values);
        let parent = if saved && rec.disk().is_some() { rec.disk().and_then(|d| d.parent.clone()) } else { rec.parent().map(str::to_owned) };
        let Some(parent) = parent.filter(|p| !p.trim().is_empty()) else { break };
        if !seen.insert(fold_key(&parent).into_owned()) {
            break;
        }
        match store.find_typed(rec.type_name(), &parent).filter(|p| store.record(*p).is_live() && !(saved && store.record(*p).is_new())) {
            Some(next) => cur = next,
            None => {
                tail = Some(parent);
                break;
            }
        }
    }
    let mut fields = BTreeMap::new();
    for values in layers.iter().rev() {
        for (k, v) in values.iter() {
            fields.insert(fold_key(k).into_owned(), (k.to_owned(), v.clone()));
        }
    }
    let source_file = store.gdt(first.gdt()).file_name().to_owned();
    Some(Chain { fields, tail, type_name: store.record(cur).type_name().to_owned(), source_file })
}

fn signature(c: &Chain) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (k, (_, v)) in &c.fields {
        k.hash(&mut h);
        v.hash(&mut h);
    }
    c.tail.as_deref().map(fold_key).hash(&mut h);
    h.finish()
}

/// What the saved version of `id` is.
pub fn state(store: &AssetStore, id: RecordId) -> SavedState {
    let rec = store.record(id);
    if !rec.is_live() || rec.is_stock() || !rec.type_name().eq_ignore_ascii_case("material") {
        return SavedState::None;
    }
    let Some(saved) = chain(store, id, true) else { return SavedState::New };
    let draft = chain(store, id, false);
    if draft.as_ref().is_some_and(|d| d.fields == saved.fields && d.tail.as_deref().map(fold_key) == saved.tail.as_deref().map(fold_key)) {
        return SavedState::Same;
    }
    SavedState::Differs { twin: twin_name(rec.name()), sig: signature(&saved) }
}

/// The saved twin of `id` for the overlay, when it has unsaved changes.
fn twin_entry(store: &AssetStore, id: RecordId) -> Option<GdtEntry> {
    let SavedState::Differs { twin, .. } = state(store, id) else { return None };
    let c = chain(store, id, true)?;
    Some(GdtEntry {
        name: twin,
        gdf: c.tail.is_none().then(|| format!("{}.gdf", c.type_name)),
        parent: c.tail,
        fields: c.fields.into_values().collect(),
        source_file: c.source_file,
    })
}

/// The saved twins of the materials among the overlay's `entries` (they are every asset an unsaved change reaches).
pub fn twin_entries(store: &AssetStore, entries: &[GdtEntry]) -> Vec<GdtEntry> {
    let mut seen = HashSet::new();
    entries
        .iter()
        .filter_map(|e| store.find_typed("material", &e.name))
        .filter(|id| seen.insert(*id))
        .filter_map(|id| twin_entry(store, id))
        .collect()
}

/// The side a single view keeps once the saved state is `state`: Saved only while there is a saved version that
/// differs.
pub fn side_after(side: Side, state: &SavedState) -> Side {
    if state.differs() { side } else { Side::Draft }
}

/// What the views draw: the main view's model, and the second (left) view's in side by side. In side by side the main
/// view is the draft and the second the saved version; alone, the side chosen, falling back to the draft while the
/// saved version isn't prepared.
pub fn shown<T: Clone>(side: Side, split: bool, draft: Option<&T>, saved: Option<&T>) -> (Option<T>, Option<T>) {
    if split {
        return (draft.cloned(), saved.cloned());
    }
    match (side, saved) {
        (Side::Saved, Some(s)) => (Some(s.clone()), None),
        _ => (draft.cloned(), None),
    }
}

/// Why the Saved choice can't be taken now, or `None` when it can.
pub fn saved_blocked(state: &SavedState, ready: bool, error: Option<&str>) -> Option<String> {
    match state {
        SavedState::None => Some("Only a material's preview compares with its saved version".into()),
        SavedState::New => Some("This material hasn't been saved yet".into()),
        SavedState::Same => Some("No unsaved changes reach this material".into()),
        SavedState::Differs { .. } => match (ready, error) {
            (true, _) => None,
            (false, Some(e)) => Some(format!("The saved version couldn't be drawn: {e}")),
            (false, None) => Some("Preparing the saved version…".into()),
        },
    }
}

/// A material pane's comparison: the state, the choice and the two prepared models.
#[derive(Default)]
pub struct Compare {
    pub state: SavedState,
    pub side: Side,
    /// Saved and Draft side by side, linked: one camera drives both.
    pub split: bool,
    /// The draft as last prepared.
    pub draft: Option<Arc<PreparedModel>>,
    /// The saved version as last prepared, with what it was prepared for (the state's signature and the shape).
    pub saved: Option<(u64, Arc<PreparedModel>)>,
    pub error: Option<String>,
    pub job: Option<Task<()>>,
    /// The second viewport while side by side (the saved version), and the focus its viewport takes.
    pub twin: Option<super::pane::View>,
    pub twin_focus: Option<FocusHandle>,
}

impl Compare {
    /// The saved model when it was prepared for `key`.
    pub fn saved_for(&self, key: u64) -> Option<&Arc<PreparedModel>> {
        self.saved.as_ref().filter(|(k, _)| *k == key).map(|(_, m)| m)
    }

    /// Forgets everything prepared and goes back to the draft alone (the pane fell back, or the asset was saved).
    pub fn reset_models(&mut self) {
        self.draft = None;
        self.saved = None;
        self.error = None;
        self.job = None;
    }
}

/// The key a saved preparation is kept under: the saved values and the shape they're drawn on.
pub fn saved_key(sig: u64, shape: ap_render::assets::shapes::PreviewShape) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    sig.hash(&mut h);
    format!("{shape:?}").hash(&mut h);
    h.finish()
}

// ── The pane's side ──────────────────────────────────────────────────────────────────────────────────────────────

/// What the Saved choice says on hover.
const SAVED_TIP: &str = "The material as its GDT file holds it, without this session's unsaved changes. Same camera, lighting, shape and output.";
const DRAFT_TIP: &str = "The material with this session's unsaved changes, as it will save.";
const SPLIT_TIP: &str = "Saved and Draft side by side, one camera moving both.";

impl Pane {
    /// The saved state read again from the store (after a load, an edit, a save, an undo). Leaving "differs" goes back
    /// to the draft alone and forgets the saved version. Returns whether the state changed.
    pub(super) fn refresh_saved_state(&mut self, cx: &App) -> bool {
        let now = if self.kind == Kind::Material && self.stock.is_none() { state(&self.document.read(cx).store, self.record) } else { SavedState::None };
        if now == self.compare.state {
            return false;
        }
        self.compare.side = side_after(self.compare.side, &now);
        if !now.differs() {
            self.compare.saved = None;
            self.compare.error = None;
            self.compare.job = None;
            self.compare.split = false;
            self.compare.twin = None;
        }
        self.compare.state = now;
        true
    }

    /// The key the saved version is prepared under now, while there is one.
    fn saved_key_now(&self) -> Option<u64> {
        match &self.compare.state {
            SavedState::Differs { sig, .. } => Some(saved_key(*sig, self.shared.borrow().shape)),
            _ => None,
        }
    }

    fn saved_ready(&self) -> Option<Arc<PreparedModel>> {
        self.saved_key_now().and_then(|k| self.compare.saved_for(k).cloned())
    }

    /// A draft was prepared: kept for the toggle, and what the main view draws returned (the saved version instead
    /// while Saved is chosen and still current, so a reload under Saved never flashes the draft).
    pub(super) fn draft_arrived(&mut self, model: Arc<PreparedModel>, cx: &App) -> Arc<PreparedModel> {
        self.compare.draft = Some(model.clone());
        self.refresh_saved_state(cx);
        let saved = self.saved_ready();
        shown(self.compare.side, self.compare.split, Some(&model), saved.as_ref()).0.unwrap_or(model)
    }

    /// The material couldn't be drawn: nothing prepared is kept, and the views show the draft's failure.
    pub(super) fn compare_failed(&mut self) {
        self.compare.reset_models();
        self.compare.side = Side::Draft;
        self.compare.split = false;
        self.compare.twin = None;
    }

    /// After a draft is drawn: prepares the saved twin when there is one and it isn't prepared for these values and
    /// this shape (a draft edit keeps it), off the UI thread.
    pub(super) fn prepare_saved(&mut self, pd: &PreviewData, cx: &mut Context<Self>) {
        let SavedState::Differs { twin, .. } = self.compare.state.clone() else { return };
        let Some(key) = self.saved_key_now() else { return };
        if self.compare.saved_for(key).is_some() {
            return self.show_compare(cx);
        }
        let shape = self.shared.borrow().shape;
        let pd = pd.clone();
        let label = format!("saved preview of {} (material)", self.name);
        self.compare.error = None;
        let work = cx.guarded_spawn(move || crate::chrome::crash::labelled(label, move || load::load_material(&pd, &twin, shape)));
        self.compare.job = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |p, cx| {
                p.compare.job = None;
                match result {
                    Some(Outcome::Ready(r)) => p.compare.saved = Some((key, r.prepared.model.clone())),
                    Some(Outcome::Cancelled) => {}
                    Some(Outcome::Failed(f)) => {
                        let why = f.reason.unwrap_or(f.error);
                        p.log_event(&format!("saved version: {why}"));
                        p.compare.error = Some(why);
                        p.compare.side = Side::Draft;
                    }
                    None => p.compare.error = Some(text::FAILED.into()),
                }
                p.show_compare(cx);
            })
            .ok();
        }));
        cx.notify();
    }

    /// Hands each view the version it draws now. Only the models change: the camera, lighting and output stay as they
    /// are, and the render thread keeps the GPU copy of the one handed back.
    pub(super) fn show_compare(&mut self, cx: &mut Context<Self>) {
        if self.kind != Kind::Material || self.view.is_none() {
            return;
        }
        let saved = self.saved_ready();
        let (main, second) = shown(self.compare.side, self.compare.split, self.compare.draft.as_ref(), saved.as_ref());
        if let (Some(m), Some(v)) = (main, &self.view) {
            v.handle.update(move |r| r.model = Some(m));
        }
        if self.compare.split {
            if let Some(handle) = self.ensure_twin(cx) {
                handle.update(move |r| r.model = second);
            }
        } else {
            self.compare.twin = None;
        }
        self.push_camera(cx);
        cx.notify();
    }

    /// The second viewport, for side by side: same environment as the main one.
    fn ensure_twin(&mut self, cx: &mut Context<Self>) -> Option<ViewportHandle<PreviewRenderer>> {
        if let Some(t) = &self.compare.twin {
            return Some(t.handle.clone());
        }
        let env = self.view.as_ref()?.env.clone();
        let host = ViewportHost::global(cx)?;
        let stats = SharedStats::default();
        let (env2, stats2) = (env.clone(), stats.clone());
        let handle = host.add(move || {
            let mut r = PreviewRenderer::new(env2);
            r.stats = stats2;
            r
        });
        let waker = handle.redraw_waker();
        handle.update(move |r| r.waker = Some(waker));
        self.compare.twin = Some(View { handle: handle.clone(), stats, env });
        if self.compare.twin_focus.is_none() {
            self.compare.twin_focus = Some(cx.focus_handle());
        }
        Some(handle)
    }

    /// Why Saved can't be shown now, or `None`.
    pub(super) fn saved_reason(&self) -> Option<String> {
        saved_blocked(&self.compare.state, self.saved_ready().is_some(), self.compare.error.as_deref())
    }

    /// Saved or Draft in the single view (leaves side by side).
    pub fn set_compare_side(&mut self, side: Side, cx: &mut Context<Self>) {
        if side == Side::Saved && self.saved_reason().is_some() {
            return;
        }
        self.compare.side = side;
        self.compare.split = false;
        self.show_compare(cx);
    }

    /// S: the other version in the single view (from side by side, the single view on the saved version).
    pub fn toggle_saved(&mut self, cx: &mut Context<Self>) {
        let next = if self.compare.split || self.compare.side == Side::Draft { Side::Saved } else { Side::Draft };
        self.set_compare_side(next, cx);
    }

    /// Side by side on or off.
    pub fn set_compare_split(&mut self, on: bool, cx: &mut Context<Self>) {
        if on && !self.compare.state.differs() {
            return;
        }
        self.compare.split = on;
        self.show_compare(cx);
    }

    /// Whether the comparison has anything to offer (the chips show; the command works).
    pub fn compares(&self) -> bool {
        self.kind == Kind::Material && self.view.is_some() && self.error.is_none() && self.compare.draft.is_some() && self.compare.state.differs()
    }

    /// Whether the single view shows the saved version (the command's check mark).
    pub fn shows_saved(&self) -> bool {
        self.compares() && !self.compare.split && self.compare.side == Side::Saved
    }

    /// The comparison sits below the render, out of the way of the shape and framing tools.
    pub(super) fn compare_chips(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.compares() {
            return None;
        }
        let blocked = self.saved_reason();
        let split = self.compare.split;
        let (saved, draft, both) = (cx.entity(), cx.entity(), cx.entity());
        let keys: Vec<String> = crate::commands::Command::CompareSaved.info().keys.iter().map(|k| crate::commands::key_text(k)).collect();
        let tip = format!("{} switches between Saved and Draft.", keys.join(" or "));
        let group = OverlayGroup::new("preview-compare")
            .chip(
                OverlayChip::new("preview-compare-saved", "Saved")
                    .toggled(!split && self.compare.side == Side::Saved)
                    .tooltip(format!("{SAVED_TIP}\n{tip}"))
                    .disabled(blocked.clone())
                    .on_click(move |_, _, cx| saved.update(cx, |p, cx| p.set_compare_side(Side::Saved, cx))),
            )
            .chip(
                OverlayChip::new("preview-compare-draft", "Draft")
                    .toggled(!split && self.compare.side == Side::Draft)
                    .tooltip(format!("{DRAFT_TIP}\n{tip}"))
                    .on_click(move |_, _, cx| draft.update(cx, |p, cx| p.set_compare_side(Side::Draft, cx))),
            )
            .chip(
                OverlayChip::new("preview-compare-split", "Side by side")
                    .toggled(split)
                    .tooltip(SPLIT_TIP)
                    .disabled(blocked)
                    .on_click(move |_, _, cx| both.update(cx, |p, cx| p.set_compare_split(!split, cx))),
            );
        // Label the halves outside the image. Keep the controls fixed when changing sides.
        let mut row = hstack().align(Align::Center).pad_x(Space::S1);
        if split {
            row = row.child(text(Text::Caption, "Saved").fg(Fg::Muted).tooltip(SAVED_TIP));
        }
        row = row.child(spacer()).child(group).child(spacer());
        if split {
            row = row.child(text(Text::Caption, "Draft").fg(Fg::Muted).tooltip(DRAFT_TIP));
        }
        Some(row.into_any_element())
    }

    /// The frame's body: the main viewport alone, or side by side the saved half (left) and the draft (right), labelled
    /// in the row under the frame ([`Pane::compare_chips`]), both driven by the one camera.
    pub(super) fn compare_body(&self, main: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let (true, Some(t)) = (self.compare.split, &self.compare.twin) else { return main };
        let this = cx.entity();
        let mut saved_view = viewport(&t.handle).on_input(move |e, _, cx| this.update(cx, |p, cx| p.input(e, cx)));
        if let Some(f) = &self.compare.twin_focus {
            saved_view = saved_view.focus(f);
        }
        let mut saved_half =
            ViewportFrame::new("preview-compare-saved-half").body(saved_view);
        if let Some(why) = self.saved_reason() {
            saved_half = saved_half.center(OverlayText::new(why).fg(Fg::Muted));
        }
        let draft_half =
            ViewportFrame::new("preview-compare-draft-half").body(main);
        hstack().fill().gap(Space::S0_5).child(vstack().grow().child(saved_half)).child(vstack().grow().child(draft_half)).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_assets::{derived, id, root, store};

    fn set(s: &mut AssetStore, name: &str, key: &str, value: &str) {
        let rid = id(s, name);
        let _ = s.set_value(rid, key, Some(value), false, ap_model::record::Timestamp(1));
    }

    #[test]
    fn an_unchanged_material_has_nothing_to_compare_and_an_edited_one_differs() {
        let mut s = store(&[root("mtl_a", "material", &[("colorMap", "a_col"), ("materialType", "lit")])], &[]);
        let a = id(&s, "mtl_a");
        assert_eq!(state(&s, a), SavedState::Same);
        set(&mut s, "mtl_a", "colorMap", "b_col");
        assert!(matches!(state(&s, a), SavedState::Differs { twin, .. } if twin == "mtl_a#apex-saved"), "an edit differs");
        // The twin holds what the file holds, not the edit.
        let e = twin_entry(&s, a).expect("a twin");
        assert_eq!(e.fields.get("colorMap").map(String::as_str), Some("a_col"));
        assert_eq!(e.gdf.as_deref(), Some("material.gdf"));
        assert!(e.parent.is_none());
        // Back to the saved value: nothing to compare again.
        set(&mut s, "mtl_a", "colorMap", "a_col");
        assert_eq!(state(&s, a), SavedState::Same);
    }

    #[test]
    fn undo_all_ends_the_comparison_and_a_new_material_has_no_saved_version() {
        let mut s = store(&[root("mtl_a", "material", &[("colorMap", "a")])], &[]);
        let a = id(&s, "mtl_a");
        set(&mut s, "mtl_a", "colorMap", "b");
        set(&mut s, "mtl_a", "specColorMap", "c");
        assert!(state(&s, a).differs());
        s.undo_all(a, ap_model::record::Timestamp(2));
        assert_eq!(state(&s, a), SavedState::Same, "undone to what the file holds");
        let gdt = s.record(a).gdt();
        let fresh = s.create_asset("mtl_new", "material", gdt).expect("made");
        assert_eq!(state(&s, fresh), SavedState::New);
        assert!(twin_entry(&s, fresh).is_none(), "nothing saved to compare with");
    }

    #[test]
    fn a_child_compares_against_its_parents_saved_values() {
        let mut s = store(&[root("base", "material", &[("colorMap", "base_col"), ("materialType", "lit")]), derived("child", "base", &[("specColorMap", "s")])], &[]);
        let child = id(&s, "child");
        assert_eq!(state(&s, child), SavedState::Same);
        set(&mut s, "base", "colorMap", "edited");
        assert!(state(&s, child).differs(), "the parent's edit reaches the child");
        let e = twin_entry(&s, child).expect("a twin");
        assert_eq!(e.fields.get("colorMap").map(String::as_str), Some("base_col"), "merged from the saved parent");
        assert_eq!(e.fields.get("specColorMap").map(String::as_str), Some("s"));
    }

    #[test]
    fn the_signature_follows_the_saved_values_not_the_draft() {
        let mut s = store(&[root("mtl_a", "material", &[("colorMap", "a")])], &[]);
        let a = id(&s, "mtl_a");
        set(&mut s, "mtl_a", "colorMap", "b");
        let one = state(&s, a);
        set(&mut s, "mtl_a", "colorMap", "c");
        assert!(one.differs());
        assert_eq!(state(&s, a), one, "another draft edit keeps the saved preparation");
    }

    #[test]
    fn only_materials_compare() {
        let mut s = store(&[root("m", "xmodel", &[("filename", "a")])], &[]);
        set(&mut s, "m", "filename", "b");
        assert_eq!(state(&s, id(&s, "m")), SavedState::None);
        assert!(twin_entries(&s, &crate::preview::data::overlay_entries(&s)).is_empty());
    }

    #[test]
    fn the_overlay_carries_twins_for_edited_materials_only() {
        let mut s = store(&[root("mtl_a", "material", &[("colorMap", "a")]), root("mtl_b", "material", &[("colorMap", "b")])], &[]);
        set(&mut s, "mtl_a", "colorMap", "z");
        let twins = twin_entries(&s, &crate::preview::data::overlay_entries(&s));
        assert_eq!(twins.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["mtl_a#apex-saved"]);
    }

    #[test]
    fn a_single_view_shows_the_side_chosen_and_side_by_side_shows_both() {
        assert_eq!(shown(Side::Draft, false, Some(&1), Some(&2)), (Some(1), None));
        assert_eq!(shown(Side::Saved, false, Some(&1), Some(&2)), (Some(2), None));
        // The saved version still preparing: the draft stays up, the camera untouched.
        assert_eq!(shown(Side::Saved, false, Some(&1), None), (Some(1), None));
        assert_eq!(shown(Side::Draft, true, Some(&1), Some(&2)), (Some(1), Some(2)));
    }

    #[test]
    fn saved_is_kept_only_while_there_is_a_saved_version_that_differs() {
        let differs = SavedState::Differs { twin: "x".into(), sig: 1 };
        assert_eq!(side_after(Side::Saved, &differs), Side::Saved);
        for s in [SavedState::Same, SavedState::New, SavedState::None] {
            assert_eq!(side_after(Side::Saved, &s), Side::Draft, "{s:?}");
        }
    }

    #[test]
    fn the_saved_choice_says_why_it_cant_be_taken() {
        let differs = SavedState::Differs { twin: "x".into(), sig: 1 };
        assert!(saved_blocked(&differs, true, None).is_none());
        assert_eq!(saved_blocked(&differs, false, None).as_deref(), Some("Preparing the saved version…"));
        assert!(saved_blocked(&differs, false, Some("boom")).is_some_and(|r| r.contains("boom")));
        assert!(saved_blocked(&SavedState::New, false, None).is_some());
        assert!(saved_blocked(&SavedState::Same, false, None).is_some());
    }

    #[test]
    fn a_saved_preparation_is_kept_per_values_and_shape() {
        use ap_render::assets::shapes::PreviewShape;
        assert_eq!(saved_key(7, PreviewShape::Sphere), saved_key(7, PreviewShape::Sphere));
        assert_ne!(saved_key(7, PreviewShape::Sphere), saved_key(8, PreviewShape::Sphere));
    }
}
