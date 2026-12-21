//! One asset's preview (C# `PreviewPaneViewModel` and its content view models): it loads on a background task when
//! made and again 150 ms after an edit it depends on settles (AP-PREV-04, -05), says "Loading…" only once a load has
//! run 150 ms (AP-PREV-06), and drops a superseded load without a word (AP-PREV-07). The render is a viewport on the
//! app's render thread; this entity holds its camera and, for an anim, its transport.
//!
//! A load that does show "Loading…" with nothing on screen yet shows the loader with it (new in the port,
//! `ap_render::preview::loader`): the viewport draws it as its background, and where there is no viewport yet (a first
//! load, an image) the pane draws its 2D twin and hands over to the viewport when one is made. A reload leaves the
//! picture on screen alone: the status pill alone says it is loading.
//!
//! An anim's setup (camera, viewhands, weapon) is this pane's, so each tab keeps its own: see [`setup`].

mod setup;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ap_gdf::{PropertyFileKind, PropertyKind};
use ap_model::record::RecordId;
use ap_render::camera::OrbitCamera;
use ap_render::environment::Environment;
use ap_render::preview::compose::{CancelFlag, SceneProblem, ViewmodelChoice};
use ap_render::preview::load::{self, AnimReady, AnimRequest, Failure, ModelReady, Outcome, SetupRequest};
use ap_render::preview::setup::{CameraMode, SetupReport, WeaponPick};
use ap_render::preview::weapons::LiveDefs;
use ap_render::preview::loader::{self, LoaderClock, LoaderFrame, Want};
use ap_render::preview::playback::{AnimPose, PlaybackClock, PlaybackPose};
use ap_render::renderer::{PreviewRenderer, SharedStats};
use ap_render::assets::shapes::PreviewShape;
use ap_render::assets::{ClipPose, RigPose};
use ap_render_data::assets::math::Vec3;
use titanium::actions::FocusHandle;
use titanium::prelude::*;
use viewport::{ViewportHandle, ViewportHost};

use super::anim::{self, Anim};
use super::data::{self, Change, Loaded, Problem, Snap};
use super::subjects::Kind;
use super::{Hub, text};
use crate::document::Document;
use crate::guard::GuardedSpawn as _;

/// "Loading…" waits this long, so a quick load never flashes it.
pub const LOADING_DELAY_MS: u64 = 150;
/// Edits reload once they've settled this long.
pub const SETTLE_MS: u64 = 150;
/// The pane's 2D loader stays over a viewport made under it until the viewport has drawn a frame, but no longer
/// than this (a viewport that can't draw says so itself).
const HANDOFF_MAX: Duration = Duration::from_secs(2);

/// What the pane's own 2D loader is asked for (`LoaderClock::tick`): the loader while "Loading…" shows, from when it
/// came up; nothing otherwise.
fn own_want(loading_shown: bool, since: Option<Duration>) -> Want {
    match (loading_shown, since) {
        (true, Some(at)) => Want::Since(at),
        _ => Want::Idle,
    }
}

/// Whether the 2D loader still covers a viewport made under it at `now`: until the viewport has drawn, or `until`.
fn bridging(handoff: Option<Duration>, drawn: bool, now: Duration) -> bool {
    handoff.is_some_and(|until| !drawn && now < until)
}

/// What the camera was framed on: nothing yet, the bind bounds, or the first pose (which reframes once).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framed {
    Not,
    Bounds,
    Pose,
}

/// Whether a model arriving frames the camera: only the first thing a pane shows (a reload of the same asset keeps the
/// camera the user moved; a new asset is a new pane, which starts as [`Framed::Not`]) (AP-PREV-38).
fn model_framing(framed: Framed) -> bool {
    framed == Framed::Not
}

/// What an anim arriving frames on: the first pose's bounds once (also after the bind bounds it was framed on while the
/// pose was still coming), the bind bounds when it has no pose bounds, and nothing for a reload (AP-PREV-38).
fn anim_framing(framed: Framed, has_pose_bounds: bool) -> Option<Framed> {
    match (framed, has_pose_bounds) {
        (Framed::Not | Framed::Bounds, true) => Some(Framed::Pose),
        (Framed::Not, false) => Some(Framed::Bounds),
        _ => None,
    }
}

/// The render.
pub(super) struct View {
    pub handle: ViewportHandle<PreviewRenderer>,
    pub stats: SharedStats,
    pub env: Arc<Environment>,
}

pub struct Pane {
    pub record: RecordId,
    pub kind: Kind,
    pub(super) name: SharedString,
    pub(super) hub: WeakEntity<Hub>,
    pub(super) shared: super::SharedState,
    pub(super) document: Entity<Document>,
    /// A stock asset's preview reads the helper's caches (AP-PREV-02).
    pub(super) stock: Option<Arc<ap_stock::StockPreviewSource>>,
    /// The words "Loading…" stands for: preparing a stock preview, generating LODs.
    pub(super) loading_text: SharedString,
    /// Dragon started on the model's auto LODs (the loading text follows).
    generating: Arc<AtomicBool>,
    pub(super) image: Option<super::image::ImageView>,
    pub(super) slots: Vec<super::slots::Slot>,
    pub(super) recoil: Option<super::recoil::Recoil>,
    /// `APEX_PREVIEW_SPIN` ran (once per pane).
    pub(super) spin_started: bool,
    /// The transport lives in the active xanim editor (AP-PREV-58): the preview, in its usual place, has no transport
    /// rows; a small overlay names the frame and the events at it.
    pub(super) compact: bool,
    pub(super) load: Option<Task<()>>,
    cancel: Option<CancelFlag>,
    pub(super) loading: bool,
    /// A load was cut short when the pane left the view; it starts again when the pane is shown (`resume`).
    interrupted: bool,
    pub(super) loading_shown: bool,
    loading_timer: Option<Task<()>>,
    /// When this load's loader came up, on the loader's clock (`loader::now`), while "Loading…" shows.
    loader_since: Option<Duration>,
    /// The pane's own loader: the 2D one, drawn while there is no viewport to draw the 3D one in, and an image's.
    loader: LoaderClock,
    /// A viewport was made while the 2D loader was showing: it stays over the viewport until then (see
    /// [`HANDOFF_MAX`]), so the hand-over never shows an empty frame.
    handoff: Option<Duration>,
    pub(super) error: Option<String>,
    /// The error's raw words are shown under its headline ("Show details"); hidden by default.
    pub(super) error_details: bool,
    /// Why the renderer couldn't draw it (the fallback chip's tooltip).
    pub(super) fallback: Option<String>,
    /// The fallback chip shows with it (AP-PREV-43): not for a stock model, which has no approximation to offer.
    pub(super) chip: bool,
    /// "recovering: <reason>" while the render thread replaces a lost device (AP-RND-03).
    pub(super) recovering: Option<SharedString>,
    /// The failure the viewport poll last acted on, so one problem is reported once.
    reported: Option<String>,
    pub(super) view: Option<View>,
    pub(super) camera: OrbitCamera,
    framed: Framed,
    frame_bounds: Option<(Vec3, Vec3)>,
    /// Set once something is drawn (the stats go to the log, not the screen).
    pub(super) stats: Option<SharedString>,
    /// A material on show reads the ADS state (a scope lens): the "Aim down sights" chip shows.
    pub(super) reads_aim: bool,
    /// The last frame went to an HDR target (the renderer's stats, AP-PREV-46's poll): what the output chip says.
    pub(super) hdr_shown: bool,
    /// What Windows shows SDR white at on the preview's display, in nits, when the last HDR frame's display said.
    pub(super) windows_white: Option<u32>,
    /// Why the chosen sky isn't lighting the render (its bake failed): part of the problem chip.
    pub(super) light_error: Option<String>,
    /// What the composition shows; only the log says it (a recoil preview also uses it as "a scene is up").
    pub(super) caption: Option<SharedString>,
    /// What is wrong with the composition: the one amber chip, when there is anything.
    pub(super) problems: Vec<SceneProblem>,
    /// The viewhands an anim draws without its own `previewModel`, and where they came from (the Model field's hint).
    pub(super) hands_in_use: Option<(String, String)>,
    /// The default-viewhands settings this pane last loaded with.
    viewhands_setting: (Option<String>, bool),
    pub(super) summary: Option<SharedString>,
    pub(super) warnings: Vec<String>,
    /// `APEX_PREVIEW_STATS_LOG`: the full status line in the warnings' place (AP-PREV-46).
    pub(super) status_line: Option<String>,
    stats_poll: Option<Task<()>>,
    pub(super) anim: Option<Anim>,
    /// A material's Saved / Draft comparison (`saved`).
    pub(super) compare: super::saved::Compare,
    /// Files the output could not decode, relayed to the timeline (AP-SND-10).
    undecodable: Option<Task<()>>,
    /// The asset's values as the last change left them (AP-PREV-04).
    snap: Snap,
    refresh: Option<Task<()>>,
    /// The Preview lock holds this pane: it reloads on a change to any renderable asset too (AP-PREV-54).
    locked: bool,
    fingerprint: u64,
    /// How often the pane has been drawn: a view that takes the pane over after it let go shows as a draw (AP-PREV-32).
    pub(super) drawn: u64,
    grace: Option<Task<()>>,
    pub(super) focus_root: FocusHandle,
    pub(super) focus_view: FocusHandle,
    /// The setup's searchable pickers.
    pub(super) hands_pick: Entity<RefField>,
    pub(super) weapon_field: Entity<RefField>,
    /// This tab's camera: Auto, or a choice remembered for it.
    pub(super) camera_mode: CameraMode,
    /// Viewhands chosen for this preview (a valid xmodel): they win over everything.
    pub(super) hands_override: Option<String>,
    pub(super) hands_problem: Option<SharedString>,
    /// The weapon chosen for this preview, None, or Auto.
    pub(super) weapon_pick: WeaponPick,
    pub(super) weapon_problem: Option<SharedString>,
    /// The asset this clip was opened from, when the host knows it: a reference from it is verified first.
    pub(super) opener: Option<String>,
    pub(super) highlighted_note: Option<String>,
    /// How the last composition was set up, and why.
    pub(super) setup: Option<SetupReport>,
    /// The editor's view of weapons and anims, by store revision.
    live: Option<(u64, Arc<LiveDefs>)>,
    /// What the next anim load is set up with (made on the UI thread from the editor's store).
    setup_request: Option<SetupRequest>,
    _subs: Vec<Subscription>,
}

/// Whether `key` is one a preview of `kind` depends on (AP-PREV-05); notetrack keys are apart (AP-PREV-04).
fn depends(kind: Kind, schema: Option<&ap_gdf::AssetSchema>, key: &str) -> bool {
    let file_kind = schema.and_then(|s| s.properties.iter().find(|p| p.key.eq_ignore_ascii_case(key))).map(|p| (p.file_kind, p.kind));
    let k = key.to_ascii_lowercase();
    match kind {
        // Any material field can change ToolsGfx's evaluation.
        Kind::Material => true,
        Kind::Model => {
            k == "filename"
                || k == "skinoverride"
                || k.ends_with("lod")
                || k.starts_with("autogen")
                || k.ends_with("priority")
                || k == "customautogenparams"
                || key.ends_with("File")
                || matches!(file_kind, Some((PropertyFileKind::Model, _)))
        }
        // The image's source, or any texture file (AP-PREV-05).
        Kind::Image => k == "baseimage" || matches!(file_kind, Some((PropertyFileKind::Texture, _))),
        // Every key; the plan and the module's values are then compared as text.
        Kind::Weapon => true,
        Kind::Anim => {
            ["filename", "previewmodel", "model", "type", "looping", "usebones", "node", "previewattachmodel", "previewalignparenttag"].contains(&k.as_str())
                || matches!(file_kind, Some((PropertyFileKind::Anim | PropertyFileKind::Model, _)))
        }
    }
}

/// The first filled property of `file_kind` (inherited), else `filename`.
fn file_value(store: &ap_model::store::AssetStore, id: RecordId, file_kind: PropertyFileKind) -> String {
    let rec = store.record(id);
    let value = |key: &str| store.value(id, key).map(str::to_owned).or_else(|| store.inherited_value(id, key).map(str::to_owned)).unwrap_or_default();
    if let Some(schema) = store.schema(rec.type_name()) {
        for p in schema.properties.iter().filter(|p| p.file_kind == file_kind) {
            let v = value(&p.key);
            if !v.trim().is_empty() {
                return v;
            }
        }
    }
    value("filename")
}

/// The image slots a material fills (AP-PREV-14).
fn filled_slots(store: &ap_model::store::AssetStore, id: RecordId) -> usize {
    let rec = store.record(id);
    let Some(schema) = store.schema(rec.type_name()) else { return 0 };
    schema
        .properties
        .iter()
        .filter(|p| p.kind == PropertyKind::AssetRef && p.ref_type.eq_ignore_ascii_case("image"))
        .filter(|p| store.value(id, &p.key).or_else(|| store.inherited_value(id, &p.key)).is_some_and(|v| !v.trim().is_empty()))
        .count()
}

/// What a finished load tells the viewport about its loader, in the step that gives it the model.
struct Handed {
    /// The pane's 2D loader was showing since then: the viewport's carries on from it.
    adopted: Option<Duration>,
}

impl Handed {
    fn apply(&self, r: &mut PreviewRenderer, look: ap_render::preview::loader::LoaderLook, animated: bool) {
        r.loader_look = look;
        r.loader_animated = animated;
        // The host's load is over; the renderer keeps the loader up by itself while the model's GPU copy is made.
        r.loading_since = None;
        if let Some(since) = self.adopted {
            r.adopt_loader(since);
        }
    }
}

enum Request {
    Model { name: String, file: String, stock: bool },
    Material { name: String, shape: PreviewShape },
    Anim { name: String, fields: HashMap<String, String>, file: String, choice: ViewmodelChoice, parity: bool, setup: Box<SetupRequest> },
}

/// What a background load hands back.
enum Done {
    Model(Outcome<ModelReady>, Option<String>),
    Anim(Box<Outcome<AnimReady>>),
}

impl Pane {
    #[allow(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "what a pane is of: the hub, the asset, its kind, a stock source, a module waiter; and one field per line"
    )]
    pub fn new(
        hub: WeakEntity<Hub>,
        shared: super::SharedState,
        document: Entity<Document>,
        record: RecordId,
        kind: Kind,
        stock: Option<Arc<ap_stock::StockPreviewSource>>,
        waiter: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Pane {
        let name: SharedString = document.read(cx).store.record(record).name().to_owned().into();
        let session = shared.borrow().session.clone();
        let me = cx.weak_entity();
        let (hands_src, weapon_src) = (Pane::hands_source(me.clone(), document.clone()), Pane::weapon_source(me, document.clone()));
        let scripted_hands = session.scripted_hands.clone().unwrap_or_default();
        let hands_pick = cx.new(|cx| {
            RefField::with_placeholder("Viewhands", crate::editor::widgets::kind_dot("xmodel"), "xmodel", scripted_hands, text::HANDS_PLACEHOLDER, hands_src, window, cx)
        });
        let weapon_field = cx.new(|cx| {
            RefField::with_placeholder("Weapon", crate::editor::widgets::kind_dot("weapon"), "weapon", "", text::WEAPON_PLACEHOLDER, weapon_src, window, cx)
        });
        let mut registry = document.read(cx).extensions.clone();
        let mut provider = crate::persist::settings::snapshot(cx).recoil_provider.clone();
        let mut subs = vec![
            cx.observe(&document, move |this: &mut Pane, doc, cx| {
                if this.kind == Kind::Weapon && doc.read(cx).store.record(this.record).is_live() {
                    let settings = crate::persist::settings::snapshot(cx);
                    if !Arc::ptr_eq(&registry, &doc.read(cx).extensions) || provider != settings.recoil_provider {
                        registry = doc.read(cx).extensions.clone();
                        provider = settings.recoil_provider.clone();
                        this.reload_recoil(cx);
                    }
                }
                this.document_changed(cx);
            }),
            cx.subscribe_in(&hands_pick, window, |this: &mut Pane, _, e: &RefEvent, _, cx| {
                if let RefEvent::Commit(name) = e {
                    this.commit_hands(name, cx);
                }
            }),
            cx.subscribe_in(&weapon_field, window, |this: &mut Pane, _, e: &RefEvent, _, cx| {
                if let RefEvent::Commit(name) = e {
                    this.commit_weapon(name, cx);
                }
            }),
        ];
        // A change to the default viewhands (Settings, Preview) redraws the anims that fall back on them.
        if kind == Kind::Anim
            && let Some(settings) = crate::persist::settings::get(cx)
        {
            subs.push(cx.observe(&settings, |this: &mut Pane, _, cx| this.viewhands_settings_changed(cx)));
        }
        let focus_root = cx.focus_handle();
        let recoil =(kind == Kind::Weapon).then(|| super::recoil::Recoil::new(waiter, cx));
        if kind == Kind::Weapon {
            // The trigger is let go when the window deactivates or the keyboard leaves the preview (AP-PREV-63).
            subs.push(cx.observe_window_activation(window, |p: &mut Pane, window, _| {
                if !window.is_window_active() {
                    p.release_trigger();
                }
            }));
            subs.push(cx.on_focus_out(&focus_root, window, |p: &mut Pane, _, _, _| p.release_trigger()));
            subs.push(cx.on_release(|p: &mut Pane, cx| {
                // A closed preview stops waiting for its module's question; deferred so dropping a pane from inside
                // Hub::select never re-enters Entity<Hub>.
                if let (Some(r), Some(hub)) = (&p.recoil, p.hub.upgrade())
                    && let Some(ext) = r.request.as_ref().map(|q| q.extension.clone())
                {
                    let waiter = r.waiter;
                    cx.defer(move |cx| hub.update(cx, |h, cx| h.withdraw(&ext, waiter, cx)));
                }
            }));
        }
        let mut pane = Pane {
            record,
            kind,
            name,
            hub,
            shared,
            document,
            stock,
            loading_text: text::LOADING.into(),
            generating: Arc::new(AtomicBool::new(false)),
            image: (kind == Kind::Image).then(super::image::ImageView::default),
            slots: Vec::new(),
            recoil,
            spin_started: false,
            compact: false,
            load: None,
            cancel: None,
            loading: false,
            interrupted: false,
            loading_shown: false,
            loading_timer: None,
            loader_since: None,
            loader: LoaderClock::default(),
            handoff: None,
            error: None,
            error_details: false,
            fallback: None,
            chip: false,
            recovering: None,
            reported: None,
            view: None,
            camera: OrbitCamera::default(),
            framed: Framed::Not,
            frame_bounds: None,
            stats: None,
            reads_aim: false,
            hdr_shown: false,
            windows_white: None,
            light_error: None,
            caption: None,
            problems: Vec::new(),
            hands_in_use: None,
            viewhands_setting: viewhands_setting(cx),
            summary: None,
            warnings: Vec::new(),
            status_line: None,
            stats_poll: None,
            anim: None,
            compare: super::saved::Compare::default(),
            undecodable: None,
            snap: Vec::new(),
            refresh: None,
            locked: false,
            fingerprint: 0,
            drawn: 0,
            grace: None,
            focus_root,
            focus_view: cx.focus_handle(),
            hands_pick,
            weapon_field,
            camera_mode: session.initial_camera,
            hands_override: session.scripted_hands.clone(),
            hands_problem: None,
            weapon_pick: WeaponPick::Auto,
            weapon_problem: None,
            opener: None,
            highlighted_note: None,
            setup: None,
            live: None,
            setup_request: None,
            _subs: subs,
        };
        pane.snap = pane.snapshot(cx);
        // The first load starts once the hub that made this pane is done (it reaches back into the hub).
        cx.spawn(async move |this, cx| {
            this.update(cx, |p, cx| p.reload(cx)).ok();
        })
        .detach(); // detach: one step, ends at once
        pane
    }

    fn snapshot(&self, cx: &App) -> Snap {
        let store = &self.document.read(cx).store;
        if !store.record(self.record).is_live() {
            return Vec::new();
        }
        data::snapshot_all(store, self.record)
    }

    /// The store changed (AP-PREV-04): a change to a key the preview depends on, or several keys at once (a table or
    /// compare edit, a disk reload), reloads once edits settle; a notetrack edit only rebuilds the markers. A locked
    /// pane also reloads when any renderable asset changed (AP-PREV-54).
    fn document_changed(&mut self, cx: &mut Context<Self>) {
        let doc = self.document.read(cx);
        let store = &doc.store;
        if !store.record(self.record).is_live() {
            return;
        }
        let schema = store.schema(store.record(self.record).type_name()).cloned();
        let kind = self.kind;
        let now = data::snapshot_all(store, self.record);
        let fingerprint = self.locked.then(|| data::renderable_fingerprint(store));
        let change = data::classify(&self.snap, &now, ap_audio::notes::is_notetrack_key, |k| depends(kind, schema.as_deref(), k));
        self.snap = now;
        let elsewhere = fingerprint.is_some_and(|f| f != self.fingerprint);
        if let Some(f) = fingerprint {
            self.fingerprint = f;
        }
        // A save, an undo or a discard can change the saved version (or end it) without a value the preview reads
        // changing: the comparison follows, and saved values that moved are prepared again with a reload.
        if self.kind == Kind::Material && self.refresh_saved_state(cx) {
            if self.compare.state.differs() {
                self.schedule_reload(cx);
            } else {
                self.show_compare(cx);
            }
        }
        match change {
            Change::Reload => self.schedule_reload(cx),
            Change::Notetracks if elsewhere => self.schedule_reload(cx),
            Change::Notetracks => self.reload_markers(false, cx),
            Change::Nothing if elsewhere => self.schedule_reload(cx),
            // A weapon or sibling anim that bears on the setup changed (an edit, undo, rename or reload elsewhere).
            Change::Nothing if self.kind == Kind::Anim && self.setup_affected(cx) => self.schedule_reload(cx),
            Change::Nothing => {}
        }
    }

    /// The lock holds this pane (or lets it go): while it does, it follows every renderable asset (AP-PREV-54).
    pub fn set_locked(&mut self, on: bool, cx: &App) {
        self.locked = on;
        if on {
            self.fingerprint = data::renderable_fingerprint(&self.document.read(cx).store);
        }
    }

    /// Reloads 150 ms after the last change (latest wins).
    pub fn schedule_reload(&mut self, cx: &mut Context<Self>) {
        self.refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(SETTLE_MS)).await;
            this.update(cx, |p, cx| p.reload(cx)).ok();
        }));
    }

    fn hub_session(&self, cx: &App) -> super::Session {
        let _ = cx;
        self.shared.borrow().session.clone()
    }

    /// What the setup asks for: this preview's viewhands (a name that isn't an xmodel counts as none), the scripted
    /// gun, and the defaults and session choice the inferred hands fall back on (AP-PREV-22, -24).
    fn choice(&self, cx: &App) -> ViewmodelChoice {
        let store = &self.document.read(cx).store;
        let hands = self.hands_override.clone().filter(|h| store.find_typed("xmodel", h).is_some());
        let gun = self.hub_session(cx).scripted_gun.filter(|g| g.eq_ignore_ascii_case("none") || store.find_typed("xmodel", g).is_some());
        let (default_hands, prefer_default) = viewhands_setting(cx);
        ViewmodelChoice { hands, gun, last_hands: self.hub_session(cx).hands, default_hands, prefer_default, ..ViewmodelChoice::default() }
    }

    /// The settings moved: an anim reloads when its default viewhands, or which wins, changed.
    fn viewhands_settings_changed(&mut self, cx: &mut Context<Self>) {
        let now = viewhands_setting(cx);
        if now != self.viewhands_setting {
            self.viewhands_setting = now;
            self.schedule_reload(cx);
        }
    }

    /// The host says which asset this clip was opened from (a weapon whose field was followed): its reference is
    /// verified and preferred. A change recomposes.
    pub fn set_opener(&mut self, opener: Option<String>, cx: &mut Context<Self>) {
        let opener = opener.map(|o| o.trim().to_owned()).filter(|o| !o.is_empty());
        if opener != self.opener {
            self.opener = opener;
            if self.kind == Kind::Anim {
                self.schedule_reload(cx);
            }
        }
    }

    fn request(&self, cx: &App) -> std::result::Result<Request, String> {
        let doc = self.document.read(cx);
        let store = &doc.store;
        let name = self.name.to_string();
        match self.kind {
            Kind::Model => {
                // A stock model has no export file: the helper's caches are all there is to draw.
                if let Some(stock) = &self.stock {
                    return Ok(Request::Model { name: stock.name().to_owned(), file: stock.name().to_owned(), stock: true });
                }
                let file = file_value(store, self.record, PropertyFileKind::Model);
                if file.trim().is_empty() {
                    return Err("No model filename set.".into());
                }
                Ok(Request::Model { name, file, stock: false })
            }
            Kind::Material => {
                let name = self.stock.as_ref().map_or(name, |s| s.name().to_owned());
                let filled = if self.stock.is_some() { self.slots.len() } else { filled_slots(store, self.record) };
                if filled == 0 {
                    return Err("No texture slots are set on this material.".into());
                }
                if doc.root.is_none() {
                    return Err("Material previews need the BO3 install.".into());
                }
                Ok(Request::Material { name, shape: self.shared.borrow().shape })
            }
            Kind::Anim => {
                let fields = store.effective_values(self.record).iter().map(|(k, v)| (k.to_owned(), v.clone())).collect();
                let file = file_value(store, self.record, PropertyFileKind::Anim);
                Ok(Request::Anim { name, fields, file, choice: self.choice(cx), parity: parity(), setup: Box::new(self.setup_request.clone().unwrap_or_default()) })
            }
            Kind::Image | Kind::Weapon => Err(String::new()),
        }
    }

    /// Starts a load; the one before it is dropped.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        crate::clock::mark(&format!("preview: {} asked", self.name));
        if let Some(c) = self.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.load = None;
        self.set_playing(false, cx);
        if self.kind == Kind::Weapon {
            return self.reload_recoil(cx);
        }
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        if self.kind == Kind::Image {
            return self.reload_image(cancel, cx);
        }
        if self.stock.is_some() {
            // The stock caches first (the helper's first view), then the load (AP-PREV-02).
            let then = cancel.clone();
            return self.after_stock(cancel, cx, move |p, cx| p.load_after_stock(then, cx));
        }
        self.load_after_stock(cancel, cx);
    }

    fn load_after_stock(&mut self, cancel: CancelFlag, cx: &mut Context<Self>) {
        if self.kind == Kind::Material && (self.stock.is_some() || self.document.read(cx).root.is_some()) {
            self.sync_slots(cx);
        }
        if self.kind == Kind::Material {
            let doc = self.document.read(cx);
            let store = &doc.store;
            let v = |k: &str| store.value(self.record, k).or_else(|| store.inherited_value(self.record, k)).unwrap_or_default().to_owned();
            let s = text::material_summary(&v("materialType"), &v("surfaceType"));
            self.summary = (!s.is_empty()).then(|| s.into());
        }
        if self.kind == Kind::Anim {
            let live = self.live_view(cx);
            self.setup_request = Some(SetupRequest { pick: self.weapon_pick.clone(), opener: self.opener.clone(), live });
        }
        let request = match self.request(cx) {
            Ok(r) => r,
            Err(e) => {
                self.end_loading();
                self.clear_render();
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        self.begin_loading(cx);
        let Some(hub) = self.hub.upgrade() else { return };
        hub.update(cx, |h, cx| h.sync_overlay(cx));
        let this = cx.entity().downgrade();
        hub.update(cx, |h, cx| {
            h.with_data(cx, move |data, cx| {
                this.update(cx, |p, cx| p.run_load(data, request, cancel, cx)).ok();
            });
        });
    }

    fn run_load(&mut self, data: &Loaded, request: Request, cancel: CancelFlag, cx: &mut Context<Self>) {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let ready = match data {
            Ok(r) => r.clone(),
            Err(reason) => {
                // A stock model has no approximation to fall back on (AP-PREV-19).
                let error = if matches!(request, Request::Model { stock: true, .. }) {
                    "This model needs the Direct3D preview, which isn't available here.".to_owned()
                } else {
                    reason.clone()
                };
                let chip = !matches!(request, Request::Model { stock: true, .. });
                self.fail(Failure { error, reason: Some(reason.clone()) }, chip, cx);
                return;
            }
        };
        let pd = ready.pd.clone();
        let flag = cancel.clone();
        let generating = self.generating.clone();
        generating.store(false, Ordering::Relaxed);
        let root = self.document.read(cx).root.clone();
        // A failure in the load goes to the crash log as "preview of {name} ({type})" (AP-PREV-08).
        let label = format!("preview of {} ({})", self.name, self.document.read(cx).store.record(self.record).type_name());
        let work = cx.guarded_spawn(move || crate::chrome::crash::labelled(label, move || match request {
            Request::Model { name, file, stock } => {
                // Dragon's auto LODs when the install's Dragon offers them (AP-PREV-20); never for a stock model.
                let dragon = if stock { None } else { root.as_deref().and_then(dragon_for) };
                let flag_gen = generating.clone();
                let (outcome, note) = load::load_model_auto(&pd, &name, &file, dragon.as_ref(), &move || flag_gen.store(true, Ordering::Relaxed), &flag);
                Done::Model(outcome, note)
            }
            Request::Material { name, shape } => Done::Model(load::load_material(&pd, &name, shape), None),
            Request::Anim { name, fields, file, choice, parity, setup } => {
                let req = AnimRequest { name: &name, fields: &fields, anim_file: &file, choice: &choice, parity };
                Done::Anim(Box::new(load::load_anim_setup(&pd, &req, &setup, &flag)))
            }
        }));
        self.load = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |p, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match result {
                    None => p.fail(Failure { error: text::FAILED.into(), reason: None }, false, cx),
                    Some(Done::Model(o, note)) => {
                        p.apply_model(o, note, &ready.env, cx);
                        // The saved version is prepared after the draft, so the draft is never kept waiting.
                        if p.kind == Kind::Material && p.error.is_none() {
                            p.prepare_saved(&ready.pd, cx);
                        }
                    }
                    Some(Done::Anim(o)) => p.apply_anim(*o, &ready.env, cx),
                }
            })
            .ok();
        }));
    }

    pub(super) fn begin_loading(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.loading_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(LOADING_DELAY_MS)).await;
            let mut going = this
                .update(cx, |p, cx| {
                    if p.loading {
                        p.loading_shown = true;
                        // The loader comes up with the words (a reload on top of a load keeps the one that is up).
                        p.loader_since.get_or_insert_with(loader::now);
                        // Windows' "Animation effects" may have been switched since the last load.
                        titanium::tokens::motion::sync(cx);
                        p.push_camera(cx);
                        cx.notify();
                    }
                    p.loading
                })
                .unwrap_or(false);
            // While it loads, the words follow what it is doing ("Generating LODs…").
            while going {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                going = this
                    .update(cx, |p, cx| {
                        if p.generating.load(Ordering::Relaxed) && p.loading_text.as_ref() != ap_render::preview::auto_lod::GENERATING_TEXT {
                            p.loading_text = ap_render::preview::auto_lod::GENERATING_TEXT.into();
                            cx.notify();
                        }
                        p.loading
                    })
                    .unwrap_or(false);
            }
        }));
    }

    /// The load is over: the words go, and the viewport's loader with them (it fades itself away).
    pub(super) fn end_loading(&mut self) {
        if self.end_loading_quietly()
            && let Some(v) = &self.view
        {
            v.handle.update(|r| r.loading_since = None);
        }
    }

    /// [`Pane::end_loading`] without telling the viewport, for an end that tells it more in one step (a new model).
    /// Returns whether a loader was showing.
    fn end_loading_quietly(&mut self) -> bool {
        if self.loading_text.as_ref() == ap_render::preview::auto_lod::GENERATING_TEXT {
            self.loading_text = text::LOADING.into();
        }
        self.loading = false;
        self.loading_shown = false;
        self.loading_timer = None;
        self.loader_since.take().is_some()
    }

    /// A slow load shows the animated loader: the saved choice, unless Windows' "Animation effects" are off.
    pub(super) fn loader_on(&self, cx: &App) -> bool {
        self.shared.borrow().loader_animated && !cx.reduce_motion()
    }

    /// The pane's own 2D loader at this moment: an image's, and a 3D preview's while it has no viewport frame to show
    /// (before the viewport is made, and until its first frame). A viewport that is drawing shows its own.
    pub(super) fn own_loader(&mut self, cx: &App) -> LoaderFrame {
        let now = loader::now();
        // A load that ended in an error has nothing to fade to.
        let failed = !self.loading_shown && self.error.is_some();
        if !self.loader_on(cx) || failed {
            self.loader.reset();
            self.handoff = None;
            return LoaderFrame::OFF;
        }
        if self.kind != Kind::Image && let Some(v) = &self.view {
            let drawn = v.stats.lock().map_or(true, |s| s.frames > 0);
            if !bridging(self.handoff, drawn, now) {
                self.handoff = None;
                self.loader.reset();
                return LoaderFrame::OFF;
            }
            let carried = self.loader.shown_since().map_or(Want::Idle, Want::Since);
            return self.loader.tick(now, carried, false);
        }
        let want = own_want(self.loading_shown, self.loader_since);
        if self.kind != Kind::Image && want == Want::Idle {
            // A 3D load that ended without a viewport (nothing could be drawn): there is no frame to uncover.
            self.loader.reset();
            return LoaderFrame::OFF;
        }
        // An image already shown is left alone while the next one decodes.
        let covered = self.image.as_ref().is_some_and(|i| i.shown.is_some());
        self.loader.tick(now, want, covered)
    }

    /// The preview can't be drawn. The C# drew an OpenGL approximation here; the port has none, so the chip says it is
    /// approximate and the reason is its tooltip (and the message's).
    fn fail(&mut self, failure: Failure, chip: bool, cx: &mut Context<Self>) {
        self.end_loading();
        self.loader.reset();
        self.handoff = None;
        self.clear_render();
        self.compare_failed();
        let why = failure.reason.clone().unwrap_or_else(|| failure.error.clone());
        self.log_event(&format!("fallback: {why}"));
        self.chip = chip && failure.reason.is_some();
        self.fallback = failure.reason.filter(|r| *r != failure.error);
        if self.chip && self.fallback.is_none() {
            self.fallback = Some(failure.error.clone());
        }
        self.error = Some(failure.error);
        cx.notify();
    }

    pub(super) fn reported_reset(&mut self) {
        self.reported = None;
    }

    /// A prepare or fallback event in the stats log (AP-PREV-46); inert without `APEX_PREVIEW_STATS_LOG`.
    pub(super) fn log_event(&self, what: &str) {
        ap_render::preview::stats_log::append(&format!("{} | {what}", self.name));
    }

    /// Acts on what the poll of the viewport found (AP-RND-03, AP-PREV-44): a lost device shows "recovering: ..." until
    /// the new device is up; a failure falls this asset back, once.
    pub(super) fn apply_problem(&mut self, problem: Option<Problem>, cx: &mut Context<Self>) {
        match problem {
            Some(Problem::Recovering(r)) => {
                if self.recovering.as_deref() != Some(r.as_str()) {
                    self.recovering = Some(r.into());
                    cx.notify();
                }
            }
            other => {
                if self.recovering.take().is_some() {
                    cx.notify();
                }
                let Some(Problem::Failed { message, reason }) = other else { return };
                if self.reported.as_deref() == Some(message.as_str()) {
                    return;
                }
                self.reported = Some(message.clone());
                data::note_failure(&reason);
                if self.kind == Kind::Weapon {
                    self.clear_scene(Some(super::recoil_plan::CANT_DRAW.into()), Some(reason), cx);
                } else {
                    self.fail(Failure { error: message, reason: Some(reason) }, true, cx);
                }
            }
        }
    }

    /// Drops what's drawn (the viewport stays, empty, so a reload keeps its camera).
    fn clear_render(&mut self) {
        if let Some(v) = &self.view {
            v.handle.update(|r| {
                r.model = None;
                r.pose = None;
                // Nothing is left to uncover.
                r.loading_since = None;
            });
        }
        self.stats = None;
        self.caption = None;
        self.problems.clear();
        self.hands_in_use = None;
        self.warnings.clear();
        if let Some(a) = &mut self.anim {
            a.timeline.clear();
            a.poll = None;
        }
        self.anim = None;
    }

    /// The viewport, made the first time something is drawn.
    pub(super) fn ensure_view(&mut self, env: &Arc<Environment>, cx: &mut Context<Self>) -> Option<ViewportHandle<PreviewRenderer>> {
        if let Some(v) = &self.view
            && Arc::ptr_eq(&v.env, env)
        {
            return Some(v.handle.clone());
        }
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
        self.view = Some(View { handle: handle.clone(), stats, env: env.clone() });
        // The viewport's state (a lost device, a failed renderer or model, a late GPU time) is read at most once per
        // 250 ms (AP-PREV-46).
        self.stats_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                if this.update(cx, |p, cx| p.poll_stats(cx)).is_err() {
                    break;
                }
            }
        }));
        Some(handle)
    }

    fn poll_stats(&mut self, cx: &mut Context<Self>) {
        let Some(v) = &self.view else { return };
        let stats = v.stats.lock().map(|s| s.clone()).unwrap_or_default();
        let (view_error, host) = (v.handle.stats().error, ViewportHost::global(cx).map(|h| h.status()));
        let problem = data::problem(
            host.as_ref().and_then(|h| h.recovering.as_deref()),
            host.as_ref().and_then(|h| h.error.as_deref()),
            view_error.as_deref(),
            stats.model_error.as_deref(),
        );
        self.apply_problem(problem, cx);
        if stats.light_error != self.light_error {
            self.light_error = stats.light_error.clone();
            cx.notify();
        }
        if stats.reads_aim != self.reads_aim {
            self.reads_aim = stats.reads_aim;
            cx.notify();
        }
        let windows_white = stats.windows_white.map(|n| n.round() as u32);
        if stats.hdr != self.hdr_shown || windows_white != self.windows_white {
            self.hdr_shown = stats.hdr;
            self.windows_white = windows_white;
            cx.notify();
        }
        if ap_render::preview::stats_log::path().is_none() {
            return;
        }
        let light = super::pane_view::light_name(&self.shared.borrow().light);
        let line = ap_render::preview::stats_log::line(&stats, &light, self.warnings.len());
        if self.status_line.as_deref() != Some(line.as_str()) {
            if stats.width > 0 && !stats.gpu_ms.is_nan() {
                ap_render::preview::stats_log::append(&format!("{} | {line}", self.name));
            }
            self.status_line = Some(line);
            cx.notify();
        }
    }

    pub(super) fn frame_on(&mut self, bounds: (Vec3, Vec3)) {
        let (min, max) = bounds;
        self.frame_bounds = Some(bounds);
        self.camera = OrbitCamera::framed([min.x, min.y, min.z], [max.x, max.y, max.z]);
    }

    /// Back to APE's framing (Frame, F, double-click). Resets the sun.
    pub fn frame(&mut self, cx: &mut Context<Self>) {
        if let Some(b) = self.frame_bounds {
            self.frame_on(b);
            self.push_camera(cx);
        }
    }

    /// A load ended with something to draw: the words go, and the loader is handed to the viewport in the same step
    /// as the model (`Handed::apply`), so it carries on there until the model is on the GPU and fades away then.
    /// The pane's own 2D loader, when it was the one showing, stays up until the viewport has drawn a frame.
    fn hand_over(&mut self) -> Handed {
        let was_2d = self.loader.shown_since().filter(|_| self.loading_shown);
        self.end_loading_quietly();
        self.handoff = was_2d.map(|_| loader::now() + HANDOFF_MAX);
        if was_2d.is_none() {
            self.loader.reset();
        }
        Handed { adopted: was_2d }
    }

    fn apply_model(&mut self, outcome: Outcome<ModelReady>, auto_lod_note: Option<String>, env: &Arc<Environment>, cx: &mut Context<Self>) {
        let ready = match outcome {
            Outcome::Cancelled => return,
            Outcome::Failed(f) => return self.fail(f, true, cx),
            Outcome::Ready(r) => r,
        };
        let handed = self.hand_over();
        self.error = None;
        self.fallback = None;
        self.chip = false;
        self.reported = None;
        self.log_event("prepared");
        crate::clock::mark(&format!("preview: {} prepared", self.name));
        let Some(handle) = self.ensure_view(env, cx) else {
            self.error = Some("3D preview unavailable".into());
            cx.notify();
            return;
        };
        let m = ready.prepared.model.clone();
        self.warnings = m.warnings.clone();
        if self.kind == Kind::Model {
            let lods: Vec<usize> = (0..m.lods.len()).map(|i| m.triangle_count(i)).collect();
            let notes: Vec<String> = auto_lod_note.into_iter().chain(ready.prepared.conversion_note.clone()).collect();
            let bones = m.lods.first().map_or(0, |l| l.bones.len());
            let stats = text::model_stats(&text::ModelStats {
                lod_triangles: &lods,
                bones,
                materials: m.materials.len(),
                missing: m.broken_material_count(),
                notes: &notes,
            });
            self.log_event(&format!("stats | {stats}"));
            self.stats = Some(stats.into());
        }
        // A material draws the version its Saved / Draft choice shows.
        let model = if self.kind == Kind::Material { self.draft_arrived(m.clone(), cx) } else { m.clone() };
        let (look, animated) = (super::rendering::loader_look(cx), self.loader_on(cx));
        handle.update(move |r| {
            r.model = Some(model);
            r.pose = None;
            handed.apply(r, look, animated);
        });
        if model_framing(self.framed) {
            let (min, max) = m.bounds();
            self.frame_on((min, max));
            self.framed = Framed::Bounds;
        }
        self.push_camera(cx);
        self.start_spin(cx);
        cx.notify();
    }

    #[allow(clippy::too_many_lines)]
    fn apply_anim(&mut self, outcome: Outcome<AnimReady>, env: &Arc<Environment>, cx: &mut Context<Self>) {
        let ready = match outcome {
            Outcome::Cancelled => return,
            Outcome::Failed(f) => return self.fail(f, true, cx),
            Outcome::Ready(r) => r,
        };
        let handed = self.hand_over();
        self.fallback = None;
        self.chip = false;
        self.reported = None;
        self.log_event("prepared");
        crate::clock::mark(&format!("preview: {} prepared", self.name));
        let Some(handle) = self.ensure_view(env, cx) else {
            self.error = Some("3D preview unavailable".into());
            cx.notify();
            return;
        };
        let session = self.hub_session(cx);
        let clock = PlaybackClock::new(ready.duration, session.looping, session.joints);
        let model = ready.primary.model.clone();
        self.warnings = model.warnings.clone();
        for a in &ready.attached {
            self.warnings.extend(a.warnings.iter().cloned());
        }
        let (pose_model, attached, rig, clip, pose_clock) = (model.clone(), ready.attached.clone(), ready.rig, ready.clip.clone(), clock.clone());
        let (look, animated) = (super::rendering::loader_look(cx), self.loader_on(cx));
        handle.update(move |r| {
            handed.apply(r, look, animated);
            let pose = match rig {
                Some(rig) => AnimPose::Rig(RigPose::new(pose_model.clone(), attached, rig, clip)),
                None => AnimPose::Clip(ClipPose::new(pose_model.clone(), clip)),
            };
            r.model = Some(pose_model);
            r.pose = Some(Box::new(PlaybackPose::new(pose, pose_clock)));
        });
        // A new asset frames; the first pose reframes once; a reload of the same asset keeps the camera.
        match (anim_framing(self.framed, ready.framing.is_some()), ready.framing) {
            (Some(Framed::Pose), Some(b)) => {
                self.frame_on(b);
                self.framed = Framed::Pose;
            }
            (Some(Framed::Bounds), _) => {
                self.frame_on(model.bounds());
                self.framed = Framed::Bounds;
            }
            _ => {}
        }
        let audio = self.hub.upgrade().map(|h| h.update(cx, |h, _| h.sound_handle()));
        let audio: Box<dyn ap_audio::NotetrackAudio> = match audio {
            Some(a) => {
                let (tx, mut rx) = futures::channel::mpsc::unbounded::<std::path::PathBuf>();
                a.on_undecodable(move |path| {
                    tx.unbounded_send(path.to_path_buf()).ok();
                });
                self.undecodable = Some(cx.spawn(async move |this, cx| {
                    while let Some(path) = futures::StreamExt::next(&mut rx).await {
                        let alive = this.update(cx, |pane, cx| {
                            if let Some(a) = &mut pane.anim {
                                a.timeline.mark_undecodable(&path);
                                cx.notify();
                            }
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                }));
                Box::new(a)
            }
            None => Box::new(super::Silent),
        };
        let mut a = Anim::new(clock.clone(), ready.frames, ready.fps, ready.duration, audio);
        a.has_view_tag = ready.has_view_tag;
        // A recomposition (new hands, weapon, an edit) keeps the frame the user was on.
        let kept = self.anim.as_ref().map(|old| old.frame.round()).filter(|_| scripted_start().is_none());
        if let Some(f) = kept {
            let f = f.clamp(0.0, f64::from(a.last_frame));
            a.frame = f;
            clock.seek(a.seconds_at(f));
            a.update_label();
        }
        a.export_notes = ready.notetracks.clone();
        a.drawn_hands = ready.drawn_hands.clone();
        a.drawn_gun = ready.drawn_gun.clone();
        if let Some(old) = self.anim.take() {
            a.repeat_range = old.repeat_range;
            a.repeat_take = old.repeat_take;
            old.timeline.silence();
        }
        self.anim = Some(a);
        self.reload_markers(true, cx);
        self.error = (!ready.animated).then(|| text::NO_SKELETON.to_owned());
        // The provenance and counts go to the log; the viewport shows only a problem.
        self.log_event(&format!("stats | {}", ready.stats));
        if let Some(c) = &ready.caption {
            self.log_event(&format!("caption | {c}"));
        }
        for p in &ready.problems {
            self.log_event(&format!("problem | {}", p.text));
        }
        self.stats = Some(ready.stats.clone().into());
        self.caption = ready.caption.clone().map(Into::into);
        self.problems = ready.problems.clone();
        self.setup = ready.setup.clone();
        if let Some(s) = &self.setup {
            self.log_event(&format!("setup | weapon {} | {}", ap_render::preview::setup::weapon_line(s), s.weapon_reason));
            if let Some((model, via)) = &s.gun {
                self.log_event(&format!("setup | view model {model} | {via}"));
            }
        }
        self.hands_in_use = ready.hands.clone().and_then(|(h, via)| via.filter(|v| v != "chosen").map(|v| (h, v)));
        // The properties panel's Model field shows the hands in use as its hint.
        if let Some(hub) = self.hub.upgrade() {
            hub.update(cx, |_, cx| cx.notify());
        }
        if let Some(t) = scripted_start() {
            let seconds = t * ready.duration;
            clock.seek(seconds);
            if let Some(a) = &mut self.anim {
                a.frame = f64::from(t) * f64::from(a.last_frame);
                a.update_label();
            }
        }
        self.push_camera(cx);
        if std::env::var("APEX_PREVIEW_ANIM_PLAY").is_ok_and(|v| v == "1") {
            self.set_playing(true, cx);
        }
        cx.notify();
    }

    /// The timeline's markers from the exported notetracks and the GDT's actions; sound aliases resolve off the UI
    /// thread.
    fn reload_markers(&mut self, new_clip: bool, cx: &mut Context<Self>) {
        let doc = self.document.read(cx);
        let fields: HashMap<String, String> = doc.store.effective_values(self.record).iter().map(|(k, v)| (k.to_owned(), v.clone())).collect();
        let root = doc.root.clone();
        let Some(a) = &mut self.anim else { return };
        let mut markers = ap_audio::notes::export_markers(&a.export_notes, a.last_frame);
        markers.extend(ap_audio::notes::read_gdt_notes(&fields, &a.export_notes, a.last_frame));
        let has_aliases = root.is_some();
        a.alias_lookup = None;
        let generation = if new_clip {
            a.timeline.load(markers, a.last_frame, has_aliases, a.frame)
        } else {
            a.timeline.reload(markers, has_aliases)
        };
        let pending = a.timeline.pending_aliases();
        // Whoever follows the markers (the notetracks dock) hears of the new ones.
        cx.notify();
        let (Some(root), false) = (root, pending.is_empty()) else { return };
        let index = self.hub.upgrade().map(|h| h.update(cx, |h, _| h.aliases(&root)));
        let Some(index) = index else { return };
        let work = cx.guarded_spawn(move || {
            pending.into_iter().map(|alias| (alias.to_lowercase(), index.resolve(&alias))).collect::<HashMap<_, _>>()
        });
        a.alias_lookup = Some(cx.spawn(async move |this, cx| {
            if let Some(found) = work.await {
                this.update(cx, |p, cx| {
                    if let Some(a) = &mut p.anim
                        && a.timeline.apply_resolutions(generation, &found)
                    {
                        cx.notify();
                    }
                })
                .ok();
            }
        }));
    }

    /// Looking through the rig's camera: first person on and the rig has a tag.
    pub(super) fn looks_through(&self, cx: &App) -> bool {
        // A recoil preview is always first person (AP-PREV-61).
        let _ = cx;
        self.kind == Kind::Weapon || self.kind == Kind::Anim && self.anim.is_some() && self.camera_decision().first_person
    }

    /// Sends the camera, the lighting and the first-person FOV to the render thread.
    pub fn push_camera(&self, cx: &App) {
        let Some(v) = &self.view else { return };
        let session = self.hub_session(cx);
        let light = self.shared.borrow().light.clone();
        let hdr = !self.shared.borrow().sdr_output;
        let paper_white = self.shared.borrow().hdr_white.map(|n| n as f32);
        let skybox_blur = self.shared.borrow().skybox_blur;
        let background = self.shared.borrow().backdrop.renderer();
        // The loader: on or off, in the theme's colours, showing since "Loading…" came up.
        let (animated, look) = (self.loader_on(cx), super::rendering::loader_look(cx));
        let loading_since = self.loader_since.filter(|_| self.loading_shown);
        let fov = self.looks_through(cx).then(|| ap_render::camera::preview_fov(session.fov));
        let (camera, sun_pitch, sun_yaw) = (self.camera.camera(), self.camera.sun_pitch, self.camera.sun_yaw);
        let joints = session.joints;
        // The recoil preview's own ADS, as it moves; elsewhere the session's toggle.
        let aim = match &self.recoil {
            Some(r) if self.kind == Kind::Weapon => r.driver.ads(),
            _ => f32::from(u8::from(session.aim_down_sights)),
        };
        if let Some(a) = &self.anim {
            a.clock.set_show_joints(joints);
            a.clock.set_looping(session.looping);
        }
        let comparing = self.compare.split;
        let apply = move |r: &mut PreviewRenderer| {
            r.comparing = comparing;
            r.camera = camera;
            r.sun_pitch = sun_pitch;
            r.sun_yaw = sun_yaw;
            r.light = light;
            r.hdr = hdr;
            r.paper_white = paper_white;
            r.first_person_fov = fov;
            r.aim_down_sights = aim;
            r.skybox_blur = skybox_blur;
            r.background = background;
            r.loader_animated = animated;
            r.loader_look = look;
            r.loading_since = loading_since;
        };
        // Side by side, the saved half takes the same camera, lighting and output in the same step (it has no load).
        if let Some(t) = &self.compare.twin {
            let same = apply.clone();
            t.handle.update(move |r| {
                same(r);
                r.loading_since = None;
            });
        }
        v.handle.update(apply);
    }

    /// A new lighting state brings its own sun.
    /// A material preview loads again on the new shape, framed on it (the shapes differ in size). Deferred because
    /// `Hub::set_shape` calls this while the hub is leased and `reload` reaches back into the hub.
    pub fn shape_changed(&mut self, cx: &mut Context<Self>) {
        if self.kind == Kind::Material {
            self.framed = Framed::Not;
            cx.spawn(async move |this, cx| {
                this.update(cx, |p, cx| p.reload(cx)).ok();
            })
            .detach(); // detach: one step, ends at once
        }
    }

    pub fn light_changed(&mut self, cx: &mut Context<Self>) {
        self.camera.sun_pitch = None;
        self.camera.sun_yaw = None;
        self.push_camera(cx);
        cx.notify();
    }

    /// Pointer, wheel and keys over the render.
    pub(super) fn input(&mut self, e: &viewport::ViewportInput, cx: &mut Context<Self>) {
        let session = self.hub_session(cx);
        let Some(action) = super::input::action(e, self.looks_through(cx), session.fov) else { return };
        match action {
            super::input::CameraAction::Frame => self.frame(cx),
            // The recoil preview's FOV is the anim previews' (AP-PREV-36); the wheel leaves it.
            super::input::CameraAction::Fov(_) if self.kind == Kind::Weapon => {}
            super::input::CameraAction::Fov(fov) => {
                self.shared.borrow_mut().session.fov = fov;
                self.push_camera(cx);
                cx.notify();
            }
            a => {
                let light = self.shared.borrow().light.clone();
                let sun = self.view.as_ref().and_then(|v| v.env.lighting(&light).sun.map(|s| (s.pitch, s.yaw)));
                super::input::apply(&mut self.camera, a, sun);
                self.push_camera(cx);
            }
        }
    }

    // ── Transport ────────────────────────────────────────────────────────────────────────────────────────────────

    pub(super) fn has_transport(&self) -> bool {
        self.anim.is_some() && self.view.is_some()
    }

    /// Space: play or pause.
    pub fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if let Some(a) = &self.anim {
            let on = !a.playing;
            self.set_playing(on, cx);
        }
    }

    /// Plays or pauses (AP-PREV-29, -30): playing from the end with loop off starts over; pausing lands on a whole
    /// frame and silences the notetracks.
    pub fn set_playing(&mut self, on: bool, cx: &mut Context<Self>) {
        if on && !self.transport_visible(cx) {
            return;
        }
        let Some(a) = &mut self.anim else { return };
        if on == a.playing {
            return;
        }
        let looping = self.shared.borrow().session.looping && a.review.is_none();
        if on && a.duration > 0.0 {
            if !looping && a.review.is_none() && a.last_frame > 0 && a.frame >= f64::from(a.last_frame) - 1e-3 {
                a.clock.seek(0.0);
                a.frame = 0.0;
            }
            a.playing = true;
            a.start_pass();
            a.clock.set_looping(looping);
            a.clock.set_playing(true);
            a.label_at = crate::clock::now().0;
            if let Some(v) = &self.view {
                v.handle.request_redraw();
            }
            a.poll = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(anim::POLL_MS)).await;
                    let going = this.update(cx, |p, cx| p.follow_clock(cx)).unwrap_or(false);
                    if !going {
                        break;
                    }
                }
            }));
        } else if !on {
            a.review = None;
            a.timeline.set_solo(None);
            a.playing = false;
            a.poll = None;
            a.clock.set_playing(false);
            a.timeline.silence();
            // Pausing lands on a whole frame, so what is drawn is the frame the readout names (no note plays for it).
            a.park(a.frame.round() as i32);
            if let Some(v) = &self.view {
                v.handle.request_redraw();
            }
        }
        cx.notify();
    }

    /// While playing: the slider follows the clock, sounds play as markers pass, the readout updates every 100 ms.
    fn follow_clock(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(a) = &mut self.anim else { return false };
        if !a.playing {
            return false;
        }
        let frame = a.frame_of_clock();
        // A seek round-trip through the render clock can read a few ulps below the
        // start. A review never wraps, so never report a backwards tick to audio.
        a.frame = a.review.map_or(frame, |range| frame.clamp(a.frame, f64::from(range.end)));
        let _ = a.timeline.frame_changed(a.frame, true);
        let now = crate::clock::now().0;
        if let Some(range) = &mut a.review
            && range.finished(a.frame, now)
        {
            if a.repeat_range {
                a.start_pass();
                a.clock.set_playing(true);
                if let Some(v) = &self.view {
                    v.handle.request_redraw();
                }
                cx.notify();
                return true;
            }
            let target = range.target;
            self.retime_preview(target, cx);
            return false;
        }
        if now.saturating_sub(a.label_at) >= anim::LABEL_MS {
            a.label_at = now;
            a.update_label();
        }
        if !a.clock.is_playing() && a.review.is_none() {
            // Loop off: it stopped on the last frame.
            self.set_playing(false, cx);
            return false;
        }
        cx.notify();
        true
    }

    /// A user move to `frame` (slider, keys): a whole frame; plays the markers it lands on or passes.
    pub(super) fn move_to(&mut self, frame: f64, cx: &mut Context<Self>) {
        if !self.transport_visible(cx) {
            return;
        }
        if self.anim.as_ref().is_some_and(|a| a.review.is_some()) {
            self.set_playing(false, cx);
        }
        let Some(a) = &mut self.anim else { return };
        let frame = frame.round().clamp(0.0, f64::from(a.last_frame));
        a.frame = frame;
        let _ = a.timeline.frame_changed(frame, false);
        let seconds = a.seconds_at(frame);
        a.clock.seek(seconds);
        a.update_label();
        if let Some(v) = &self.view {
            v.handle.request_redraw();
        }
        cx.notify();
    }

    /// , . ← → and the step buttons: pause, then one frame, wrapping.
    pub fn step(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(a) = &self.anim else { return };
        let Some(next) = anim::stepped(a.frame, delta, a.last_frame) else { return };
        self.set_playing(false, cx);
        self.move_to(next, cx);
    }

    /// Home and End: pause on the first or last frame.
    pub fn go_to(&mut self, last: bool, cx: &mut Context<Self>) {
        let Some(a) = &self.anim else { return };
        let Some(f) = anim::gone_to(if last { i32::MAX } else { 0 }, a.last_frame) else { return };
        self.set_playing(false, cx);
        self.move_to(f, cx);
    }

    /// The frame slider (AP-PREV-31): a press pauses playback, scrubbing; the release resumes it if the press paused it.
    pub(super) fn slider(&mut self, change: SliderChange, cx: &mut Context<Self>) {
        let Some(a) = &mut self.anim else { return };
        match change {
            SliderChange::Moved(v) => {
                // The first change of a gesture is the press (the kit raises it on the press itself).
                if a.scrub_begin() {
                    a.timeline.scrub_pressed();
                    a.timeline.set_scrubbing(true);
                    self.set_playing(false, cx);
                }
                self.move_to(f64::from(v), cx);
            }
            SliderChange::Released(v) => {
                self.move_to(f64::from(v), cx);
                let Some(a) = &mut self.anim else { return };
                // The kit raises a release for a press lost off the slider too (lost capture).
                let resume = a.scrub_end();
                a.timeline.set_scrubbing(false);
                if resume {
                    self.set_playing(true, cx);
                }
            }
        }
    }

    /// Marks this pane to reload the next time it is shown (disk GDTs changed while it was hidden).
    pub(super) fn mark_disk_stale(&mut self) {
        self.interrupted = true;
    }

    /// The pane is shown again: a load cut short by `detached` (or invalidated while hidden) starts over (the
    /// that got far cheap). Deferred because `Hub::set_current` calls this while the hub is leased and `reload`
    /// reaches back into the hub.
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.interrupted) {
            cx.spawn(async move |this, cx| {
                this.update(cx, |p, cx| p.reload(cx)).ok();
            })
            .detach(); // detach: one step, ends at once
        }
    }

    /// Loop on or off, for the session.
    pub fn set_loop(&mut self, on: bool, cx: &mut Context<Self>) {
        self.shared.borrow_mut().session.looping = on;
        if let Some(a) = &self.anim {
            a.clock.set_looping(on && a.review.is_none());
        }
        cx.notify();
    }

    /// The view is gone from every window: playback stops and the notetracks go quiet (AP-PREV-32), unless
    /// a view takes the pane over within the grace.
    pub fn detached(&mut self, cx: &mut Context<Self>) {
        // A held trigger lets go with the view (AP-PREV-63), even if a view takes the pane over after.
        self.release_trigger();
        // A load nobody will see stops (issue #1: skimming weapons left their viewmodels preparing and uploading in
        // the background). A weapon's recoil preview keeps its own simulation.
        if self.loading && self.kind != Kind::Weapon {
            if let Some(c) = self.cancel.take() {
                c.store(true, Ordering::Relaxed);
            }
            self.load = None;
            self.end_loading();
            self.interrupted = true;
        }
        let drawn = self.drawn;
        self.grace = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(anim::TAKEOVER_GRACE_MS)).await;
            this.update(cx, |p, cx| {
                if anim::stops_after_grace(drawn, p.drawn) {
                    p.set_playing(false, cx);
                    if let Some(a) = &mut p.anim {
                        a.quiet();
                    }
                }
            })
            .ok();
        }));
    }
}

/// The install's Dragon, when it offers auto LODs (a registry read: off the UI thread).
fn dragon_for(root: &std::path::Path) -> Option<ap_render::preview::auto_lod::Dragon> {
    let registry = ap_files::components::ComponentRegistry::from_system()?;
    let d = registry.dragon_auto_lod(Some(&root.to_string_lossy()))?;
    ap_render::preview::auto_lod::Dragon::new(d.exe, &d.algo, d.gate_faces)
}

/// The default viewhands the settings name and whether they win over the weapon's `handModel`.
fn viewhands_setting(cx: &App) -> (Option<String>, bool) {
    let s = crate::persist::settings::snapshot(cx);
    (s.default_viewhands.as_deref().map(str::trim).filter(|h| !h.is_empty()).map(str::to_owned), s.prefer_default_viewhands)
}

/// `APEX_PREVIEW_ANIM_PARITY=1`: APE's own evaluation (a verification switch).
pub fn parity() -> bool {
    std::env::var("APEX_PREVIEW_ANIM_PARITY").is_ok_and(|v| v == "1")
}

/// `APEX_PREVIEW_ANIM_T=<0..1>`: open paused at that normalised time.
fn scripted_start() -> Option<f32> {
    std::env::var("APEX_PREVIEW_ANIM_T").ok()?.trim().parse::<f32>().ok().map(|t| t.clamp(0.0, 1.0))
}

impl Drop for Pane {
    fn drop(&mut self) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Relaxed);
        }
        if let Some(a) = &self.anim {
            a.clock.set_playing(false);
            a.timeline.silence();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prev_21_the_anim_file_is_the_first_filled_anim_file_property_else_filename_inherited() {
        use crate::test_assets::{derived, id, prop, root, store};
        let mut anim_a = prop("fileA", "File A", PropertyKind::Text, "");
        anim_a.file_kind = PropertyFileKind::Anim;
        let mut anim_b = prop("fileB", "File B", PropertyKind::Text, "");
        anim_b.file_kind = PropertyFileKind::Anim;
        let mut model = prop("skel", "Skeleton", PropertyKind::Text, "");
        model.file_kind = PropertyFileKind::Model;
        let blocks = [
            root("base", "xanim", &[("filename", "plain.xanim_bin"), ("skel", "m.xmodel_bin"), ("fileB", "b.xanim_bin")]),
            derived("child", "base", &[]),
            derived("own", "base", &[("fileA", "a.xanim_bin")]),
            root("bare", "xanim", &[("filename", "plain.xanim_bin")]),
        ];
        let mut s = store(&blocks, &[]);
        s.set_schema(std::sync::Arc::new(ap_gdf::AssetSchema::new("xanim", "xanim.gdf", vec![prop("filename", "File", PropertyKind::Text, ""), anim_a, anim_b, model])));
        assert_eq!(file_value(&s, id(&s, "own"), PropertyFileKind::Anim), "a.xanim_bin", "the first filled one in schema order");
        assert_eq!(file_value(&s, id(&s, "child"), PropertyFileKind::Anim), "b.xanim_bin", "inherited through the parent");
        assert_eq!(file_value(&s, id(&s, "bare"), PropertyFileKind::Anim), "plain.xanim_bin", "else filename");
        assert_eq!(file_value(&s, id(&s, "child"), PropertyFileKind::Model), "m.xmodel_bin");
    }

    #[test]
    fn the_panes_own_loader_shows_with_loading_and_from_when_it_came_up() {
        let at = Duration::from_millis(700);
        assert_eq!(own_want(true, Some(at)), Want::Since(at));
        // Not yet 150 ms in (no words, so no loader), or over: nothing.
        assert_eq!(own_want(false, None), Want::Idle);
        assert_eq!(own_want(false, Some(at)), Want::Idle);
        assert_eq!(own_want(true, None), Want::Idle);
        // AP-PREV-06's wait is the loader's own.
        assert_eq!(Duration::from_millis(LOADING_DELAY_MS), loader::DEBOUNCE);
    }

    #[test]
    fn the_2d_loader_covers_a_new_viewport_until_its_first_frame_and_never_for_long() {
        let until = Duration::from_secs(10);
        assert!(bridging(Some(until), false, Duration::from_secs(9)), "made, not drawn yet: still covered");
        assert!(!bridging(Some(until), true, Duration::from_secs(9)), "its first frame is up");
        assert!(!bridging(Some(until), false, until), "a viewport that never draws isn't hidden for ever");
        assert!(!bridging(None, false, Duration::ZERO), "no hand-over under way");
    }

    #[test]
    fn a_first_load_runs_the_loader_through_the_pane_then_the_viewport_as_one_animation() {
        // The pane: quiet for 150 ms, then its 2D loader from the time "Loading…" came up.
        let mut pane = LoaderClock::default();
        let shown = Duration::from_millis(1150);
        assert_eq!(pane.tick(Duration::from_millis(1100), own_want(false, None), false), LoaderFrame::OFF);
        let mid = pane.tick(Duration::from_millis(1210), own_want(true, Some(shown)), false);
        assert!(mid.shown && (mid.intensity - 0.5).abs() < 1e-3 && mid.animating);
        // The model is prepared at 1.9 s: the viewport's loader takes over where the pane's is (full, no second ease),
        // keeps going while the GPU copy is made, and fades when it lands.
        let mut viewport = LoaderClock::default();
        viewport.adopt(pane.shown_since().expect("the pane's loader is up"));
        let carried = viewport.tick(Duration::from_millis(1900), Want::Quiet, false);
        assert_eq!((carried.shown, carried.intensity), (true, 1.0));
        let fade = viewport.tick(Duration::from_millis(1950), Want::Idle, true);
        assert!(fade.shown && fade.animating);
        assert_eq!(viewport.tick(Duration::from_millis(1950) + loader::FADE_OUT, Want::Idle, true), LoaderFrame::OFF, "settled a moment later");
        // A reload with the model on screen leaves it alone: no loader at all, only the words.
        assert_eq!(viewport.tick(Duration::from_millis(5000), Want::Since(Duration::from_millis(4900)), true), LoaderFrame::OFF);
        assert_eq!(viewport.tick(Duration::from_millis(6000), Want::Idle, true), LoaderFrame::OFF);
    }

    #[test]
    fn ap_prev_05_dependency_keys() {
        assert!(depends(Kind::Model, None, "filename"));
        assert!(depends(Kind::Model, None, "mediumLod"));
        assert!(depends(Kind::Model, None, "autogenLod1"));
        assert!(depends(Kind::Model, None, "lod4File"));
        assert!(!depends(Kind::Model, None, "physicsPreset"));
        assert!(depends(Kind::Material, None, "anything"));
        for k in ["filename", "previewModel", "model", "type", "looping", "useBones", "node", "previewAttachModel", "previewAlignParentTag"] {
            assert!(depends(Kind::Anim, None, k), "{k}");
        }
        assert!(!depends(Kind::Anim, None, "customnote0action"));
    }

    #[test]
    fn ap_prev_38_a_reload_keeps_the_camera_a_new_asset_reframes_and_the_first_pose_reframes_once() {
        // A pane is made per asset, so a new asset always starts unframed and frames on what it first shows.
        assert!(model_framing(Framed::Not));
        assert_eq!(anim_framing(Framed::Not, true), Some(Framed::Pose));
        assert_eq!(anim_framing(Framed::Not, false), Some(Framed::Bounds));
        // Framed on the bind bounds, then the first pose arrives: reframes, once.
        assert_eq!(anim_framing(Framed::Bounds, true), Some(Framed::Pose));
        assert_eq!(anim_framing(Framed::Pose, true), None);
        // A reload of the same asset (a model or an anim again) keeps whatever camera the user left.
        assert!(!model_framing(Framed::Bounds) && !model_framing(Framed::Pose));
        assert_eq!(anim_framing(Framed::Bounds, false), None);
        assert_eq!(anim_framing(Framed::Pose, false), None);
    }
}
