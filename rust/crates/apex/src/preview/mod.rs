//! The 3D preview (AP-PREV): the docked pane at the top of the left column (over the asset list, where APE has it) for
//! every asset, an xanim's included, its own window, and the Preview layout. One [`Hub`] per main window holds what every preview shares — the
//! install's render data, the lighting state, the session's first-person and playback choices, the one sound output —
//! and what the dock shows: the active tab's subjects, the lock, the cached previews of referenced assets.
//!
//! Splits: `data` (the install's render data and the GDT overlay), `subjects` (what can be shown), `pane` and
//! `pane_view` (one preview: load, camera, transport, overlays), `anim` (the transport), `input` (camera controls),
//! `dock` (the dock's header and placement), `window` (the pop-out), `text` (every string).
//!
//! The heavy lifting (preparing models, the composed viewmodel, the playback clock) is `ap_render::preview`; the UI
//! thread only ever starts work and takes results.

mod anim;
mod data;
mod dock;
mod dock_pane;
mod image;
pub mod input;
pub mod notes;
mod pane;
mod pane_view;
mod recoil;
mod recoil_plan;
pub mod rendering;
mod saved;
mod views;
mod sims;
mod slots;
mod spin;
pub mod subjects;
mod text;
mod window;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use ap_audio::{SoundAliasIndex, SoundHandle, SoundOutput};
use ap_model::record::RecordId;
use ap_render::assets::shapes::PreviewShape;
use ap_render::environment::Light;
use ap_render_data::lighting::PreviewLightState;
use titanium::actions::gpui::{AnyWindowHandle, Global};
use titanium::prelude::*;
use viewport::ViewportHost;

use crate::commands::Command;
use crate::document::Document;
use crate::guard::GuardedSpawn as _;
use crate::workbench::Workbench;

pub use data::{MAX_FPS, device_idle, force_warp};
pub use dock::DockView;
pub use pane::Pane;
use data::Loaded;
use subjects::{Kind, Subject};

/// Referenced-asset previews kept, oldest dropped (AP-PREV-52).
const SUBJECT_CACHE: usize = 6;

/// Why an xanim's own preview isn't showing: the preview is switched off.
const ANIM_HIDDEN_OFF: &str = "Preview is off";
/// The editor's way back to its own preview (beside why it isn't showing).
pub const SHOW_THIS_ANIMATION: &str = "Show this animation";

/// What the session remembers across previews (AP-PREV-34, -27): first person, its FOV, the joints, loop, the hands
/// last chosen. Scripted-verification hooks set the first values (AP-PREV-71).
#[derive(Clone, Debug)]
pub struct Session {
    pub initial_camera: ap_render::preview::setup::CameraMode,
    /// `cg_fov`, 65–120.
    pub fov: f64,
    pub joints: bool,
    pub looping: bool,
    /// Scope lenses written for the preview draw as in ADS (the recoil preview uses its own ADS instead).
    pub aim_down_sights: bool,
    pub hands: Option<String>,
    pub scripted_hands: Option<String>,
    pub scripted_gun: Option<String>,
}

impl Default for Session {
    fn default() -> Self {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let fov = var("APEX_PREVIEW_ANIM_FOV").and_then(|v| v.trim().parse::<f64>().ok()).map_or(65.0, |v| v.clamp(65.0, 120.0));
        let hands = var("APEX_PREVIEW_ANIM_HANDS");
        Session {
            initial_camera: match var("APEX_PREVIEW_ANIM_FP").as_deref() {
                Some("1") => ap_render::preview::setup::CameraMode::FirstPerson,
                Some("0") => ap_render::preview::setup::CameraMode::Orbit,
                _ => ap_render::preview::setup::CameraMode::Auto,
            },
            fov,
            joints: var("APEX_PREVIEW_ANIM_JOINTS").is_some_and(|v| v == "1"),
            looping: true,
            aim_down_sights: false,
            hands: hands.clone(),
            scripted_hands: hands,
            scripted_gun: var("APEX_PREVIEW_ANIM_GUN"),
        }
    }
}

/// What every preview reads while the hub may be busy (a pane never reaches into the hub's entity for it): the
/// lighting state and the session's choices. UI thread only.
pub struct Shared {
    /// A lighting state, or an SSI whose sky Apex bakes.
    pub light: Light,
    /// What a material is previewed on, saved.
    pub shape: PreviewShape,
    /// Every preview draws the sRGB picture, on an HDR display too (saved); off, each draws for its display.
    pub sdr_output: bool,
    /// What the HDR preview shows SDR white at, in nits (saved); `None` follows Windows.
    pub hdr_white: Option<u32>,
    /// How much the sky is blurred behind the model, 0 (off) to 1 (saved).
    pub skybox_blur: f32,
    /// What is behind the model: the sky, a studio or a solid grey (saved).
    pub backdrop: rendering::Backdrop,
    /// A slow load shows the animated loader (saved); off, only its words.
    pub loader_animated: bool,
    pub session: Session,
}

pub type SharedState = Rc<RefCell<Shared>>;

/// A sound output that plays nothing (no output could be made).
pub(crate) struct Silent;

impl ap_audio::NotetrackAudio for Silent {
    fn play(&self, _: &Path, _: f32) {}
    fn stop_all(&self) {}
}

type Waiter = Box<dyn FnOnce(&Loaded, &mut App)>;

/// The render data: not asked for yet, loading (with who waits), or loaded.
enum DataState {
    Idle,
    Loading(Vec<Waiter>, #[allow(dead_code, reason = "held: dropping it would cancel the load")] Task<()>),
    Done(Loaded),
}

/// What the lock holds (AP-PREV-54).
struct Locked {
    pane: Entity<Pane>,
    name: String,
}

/// What the window's layout last worked out and measured, for the preview's splitters (AP-SHELL-26, -28): written as
/// the window draws, read by the pointer's handlers.
#[derive(Default)]
pub(crate) struct Frame {
    /// The left column's width as drawn (fitted to the window), 0 before the first frame.
    pub width: Cell<f32>,
    /// The window's size when it last drew.
    pub window: Cell<(f32, f32)>,
    /// The card body's size, as an xanim's editor last drew it (its properties panel is sized within it).
    pub body: titanium::workspace::Size,
    /// The left column's size, as last drawn.
    pub column: titanium::workspace::Size,
}

pub struct Hub {
    bench: WeakEntity<Workbench>,
    document: Option<Entity<Document>>,
    data: DataState,
    synced_revision: u64,
    /// Bumped whenever `.gdt` files change on disk or are saved, so an in-flight `data::load` invalidates itself.
    disk_epoch: u64,
    pub(crate) shared: SharedState,
    sound: Option<SoundOutput>,
    aliases: Option<(std::path::PathBuf, Arc<SoundAliasIndex>)>,
    // ── The dock ──
    active: Option<RecordId>,
    pub(crate) subjects: Vec<Subject>,
    subject: Option<usize>,
    chosen: HashMap<RecordId, RecordId>,
    /// The preview may be off or pinned when the user follows an animation reference.
    anim_openers: HashMap<RecordId, String>,
    own: HashMap<RecordId, Entity<Pane>>,
    cache: VecDeque<(RecordId, Entity<Pane>)>,
    pub(crate) current: Option<Entity<Pane>>,
    locked: Option<Locked>,
    /// The subject list's rebuild, 150 ms after the last reference edit (AP-PREV-51).
    subject_refresh: Option<Task<()>>,
    dock: Entity<DockView>,
    /// The left column's dock (`titanium::dock`) holding the preview as a pane; its floating window is the pop-out
    /// (AP-PREV-55).
    panes: Entity<titanium::dock::Dock>,
    panel: Arc<dyn titanium::dock::PanelView>,
    /// The window's extension preview modules (made on the first recoil preview).
    sims: Option<sims::Sims>,
    pub(crate) frame: Frame,
    // ── Layout ──
    pub floating: bool,
    pub maximized: bool,
    popout: Option<AnyWindowHandle>,
    /// The app is closing: the pop-out closing with it doesn't dock the preview.
    exiting: bool,
    /// Turned off (View › Show preview, Ctrl+Alt+P; saved): nothing loads, the pane folds to a line saying so.
    pub(crate) off: bool,
    _subs: Vec<Subscription>,
}

struct HubGlobal(Entity<Hub>);

impl Global for HubGlobal {}

/// The main window's hub, once made.
pub fn hub(cx: &App) -> Option<Entity<Hub>> {
    cx.try_global::<HubGlobal>().map(|g| g.0.clone())
}

fn light_from(name: &str) -> Option<PreviewLightState> {
    PreviewLightState::ALL.into_iter().find(|s| format!("{s:?}").eq_ignore_ascii_case(name.trim()))
}

impl Hub {
    /// Makes the window's hub (the workbench calls this once) and follows the workbench's active tab.
    pub fn install(bench: &Entity<Workbench>, window: &mut Window, cx: &mut App) -> Entity<Hub> {
        let saved = crate::persist::settings::snapshot(cx);
        // APEX_PREVIEW_LIGHTSTATE wins over the saved state (AP-PREV-42).
        let light = match std::env::var("APEX_PREVIEW_LIGHTSTATE").ok().and_then(|v| light_from(&v)) {
            Some(s) => Light::Preset(s),
            None => match saved.preview_sky.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(ssi) => Light::Ssi(ssi.to_owned()),
                None => Light::Preset(light_from(&saved.preview_light_state).unwrap_or(PreviewLightState::Morning)),
            },
        };
        let shape = saved.preview_shape.as_deref().and_then(PreviewShape::from_name).unwrap_or_default();
        let off = saved.preview_off;
        let floating = saved.preview_floating && !off;
        let weak = bench.downgrade();
        let saved_window = saved.preview_window.clone();
        let hub = cx.new(|cx: &mut Context<Hub>| {
            let me = cx.entity().downgrade();
            let dock = cx.new(|_| DockView::new(me.clone()));
            let options = window::dock_options(me.clone(), saved_window.as_ref());
            let panes = cx.new(|cx| titanium::dock::Dock::with_options("preview-dock", options, window, cx));
            let panel = titanium::dock::pane(cx.new(|cx| dock_pane::PreviewPane::new(me.clone(), dock.clone(), cx)));
            panes.update(cx, |d, cx| {
                let layout = titanium::dock::DockLayout::tabs().panel_view(panel.clone(), cx);
                d.area().update(cx, |a, cx| a.set_center(layout, window, cx));
            });
            let follow = cx.observe_in(bench, window, |hub: &mut Hub, bench, window, cx| hub.follow(&bench, window, cx));
            // Closing the simulators is a step of `exit.rs` (AP-BOOT-21).
            Hub {
                bench: weak,
                document: None,
                data: DataState::Idle,
                synced_revision: u64::MAX,
                disk_epoch: 0,
                shared: Rc::new(RefCell::new(Shared {
                    light,
                    shape,
                    sdr_output: saved.preview_sdr_output,
                    hdr_white: saved.preview_hdr_white,
                    skybox_blur: rendering::blur_amount(saved.preview_skybox_blur),
                    backdrop: rendering::Backdrop::from_saved(saved.preview_background.as_deref(), saved.preview_background_shade, saved.preview_studio_grid),
                    loader_animated: saved.preview_loader_animated,
                    session: Session::default(),
                })),
                sound: None,
                aliases: None,
                active: None,
                subjects: Vec::new(),
                subject: None,
                chosen: HashMap::new(),
                anim_openers: HashMap::new(),
                own: HashMap::new(),
                cache: VecDeque::new(),
                current: None,
                locked: None,
                subject_refresh: None,
                dock,
                panes,
                panel,
                sims: None,
                frame: Frame::default(),
                floating: false,
                maximized: false,
                popout: None,
                exiting: false,
                off,
                _subs: vec![follow],
            }
        });
        cx.set_global(HubGlobal(hub.clone()));
        if floating {
            // Opened once the main window is shown (AP-PREV-55).
            let hub = hub.clone();
            window.defer(cx, move |window, cx| hub.update(cx, |h, cx| h.set_floating(true, window, cx)));
        }
        hub
    }

    fn has_install(&self, cx: &App) -> bool {
        self.document.as_ref().is_some_and(|d| d.read(cx).root.is_some())
    }

    /// The workbench changed: a new document, another active tab, closed tabs.
    fn follow(&mut self, bench: &Entity<Workbench>, window: &mut Window, cx: &mut Context<Self>) {
        let (document, active, open) = {
            let b = bench.read(cx);
            (b.document.clone(), b.tabs.active_id(), b.tabs.open.iter().map(|t| t.id).collect::<Vec<_>>())
        };
        if document.as_ref().map(Entity::entity_id) != self.document.as_ref().map(Entity::entity_id) {
            self.document = document.clone();
            if let Some(d) = &document {
                // A changed reference on the active asset re-picks the subjects.
                self._subs.push(cx.observe_in(d, window, |hub: &mut Hub, _, window, cx| hub.document_changed(window, cx)));
            }
        }
        // A closed tab's own preview goes with it, unless the lock holds it.
        let locked = self.locked.as_ref().map(|l| l.pane.entity_id());
        self.own.retain(|id, pane| open.contains(id) || Some(pane.entity_id()) == locked);
        self.chosen.retain(|id, _| open.contains(id));
        self.anim_openers.retain(|id, _| open.contains(id));
        if active != self.active {
            self.active = active;
            self.refresh_subjects(window, cx);
        }
    }

    /// Turns the preview off or on (issue #1). Off, every pane leaves the view (their loads stop) and none is made
    /// until it's on again; a floating or maximized preview docks first.
    pub(crate) fn set_off(&mut self, off: bool, window: &mut Window, cx: &mut Context<Self>) {
        if off == self.off {
            return;
        }
        if off {
            if self.floating {
                self.set_floating(false, window, cx);
            }
            if self.maximized {
                self.set_maximized(false, cx);
            }
        }
        self.off = off;
        if let Some(s) = crate::persist::settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.preview_off = off));
        }
        if off {
            self.set_current(None, cx);
        } else {
            self.refresh_subjects(window, cx);
        }
        self.notify_bench(cx);
    }

    fn document_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.off {
            return;
        }
        let (Some(d), Some(active)) = (self.document.clone(), self.active) else { return };
        if !d.read(cx).store.record(active).is_live() {
            return;
        }
        let has = self.has_install(cx);
        let own = self.own_kind(active, cx);
        let now = subjects::subjects_in(d.read(cx), active, has, own.as_ref().map(|o| o.0));
        // A weapon whose preview module's extension went on or off gains or loses its recoil preview (AP-PREV-03).
        let own_changed = self.own.get(&active).is_some_and(|p| Some(p.read(cx).kind) != own.as_ref().map(|o| o.0))
            // A stock asset whose fields just arrived previews at once, not after the settle (no stale "no helper").
            || (own.is_some() && self.subjects.first().map(|s| s.record) != Some(active));
        if own_changed {
            self.refresh_subjects(window, cx);
        } else if now != self.subjects {
            // Reference edits arrive per keystroke: the list is rebuilt once they settle (AP-PREV-51).
            self.subject_refresh = Some(cx.spawn_in(window, async move |hub, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(pane::SETTLE_MS)).await;
                hub.update_in(cx, |h, window, cx| h.refresh_subjects(window, cx)).ok();
            }));
        }
    }

    /// What `id` previews as itself: its type's preview, a weapon's recoil preview while an extension with a preview
    /// module is on for it (with the install), or a stock asset's from the helper's caches.
    fn own_kind(&self, id: RecordId, cx: &App) -> Option<(Kind, Option<Arc<ap_stock::StockPreviewSource>>)> {
        let d = self.document.as_ref()?.read(cx);
        let store = &d.store;
        let has = d.root.is_some();
        let type_name = store.record(id).type_name().to_owned();
        if store.is_stock(id) {
            let origin = d.stock_origins.get(&id)?;
            let kind = origin.kind();
            if origin.loading || !origin.problem.is_empty() || !ap_stock::StockLibrary::has_preview_cache(&kind) {
                return None;
            }
            let library = self.stock_library(cx)?;
            if !library.can_ask() && !library.is_cached(&origin.engine_type, &origin.name) {
                return None;
            }
            let k = match kind.as_str() {
                "image" => Kind::Image,
                "material" => Kind::Material,
                "xmodel" if has => Kind::Model,
                _ => return None,
            };
            return Some((k, Some(Arc::new(ap_stock::StockPreviewSource::new(library, origin.clone())))));
        }
        if has && ap_model::store::is_weapon_type(&type_name) {
            let ext = ap_ext::AssetExtensions::read(store, id, d.extension_schemas(&type_name));
            if ext.recoil_request(None).is_some() {
                return Some((Kind::Weapon, None));
            }
        }
        subjects::kind_of(&type_name, has).map(|k| (k, None))
    }

    /// The active tab's stock origin, when it is a shipped asset.
    pub(crate) fn active_stock(&self, cx: &App) -> Option<ap_stock::StockOrigin> {
        let d = self.document.as_ref()?.read(cx);
        let id = self.active?;
        if !d.store.is_stock(id) {
            return None;
        }
        d.stock_origins.get(&id).cloned()
    }

    // ── The docked size (AP-PREV-57) ──

    /// The left column's width: as drawn (fitted to the window), else the saved width.
    pub(crate) fn column_width(&self, cx: &App) -> f32 {
        let drawn = self.frame.width.get();
        if drawn > 0.0 { drawn } else { crate::persist::settings::snapshot(cx).restored_explorer_width() as f32 }
    }

    /// Fit a material and one compact strip by default. Respect an explicit splitter position
    /// and base the decision on the document, so inspecting a channel never resizes the dock.
    pub(crate) fn preview_height(&self, cx: &App) -> f32 {
        let settings = crate::persist::settings::snapshot(cx);
        let requested = settings.restored_preview_height(f64::from(self.column_width(cx))) as f32;
        let material = self.active.zip(self.document.as_ref()).is_some_and(|(id, doc)| {
            doc.read(cx).store.record(id).type_name().eq_ignore_ascii_case("material")
        });
        if material && settings.preview_pane_height.is_none() { requested.max(slots::MATERIAL_HEIGHT) } else { requested }
    }

    /// Allow the map strip to yield before the viewport in a short dock.
    fn material_room(&self, window: &Window, cx: &App) -> f32 {
        use crate::chrome::layout;
        if self.floating || self.maximized {
            return f32::from(window.bounds().size.height) - layout::TITLE_BAR;
        }
        let column = self.frame.column.get().1;
        let column = if column > 0. { column } else { self.frame.window.get().1 - layout::TITLE_BAR };
        layout::preview_row(column, layout::FILTERS_HEIGHT, self.preview_height(cx))
    }

    /// The card body's width as last drawn; a first frame's guess before that.
    fn body_width(&self) -> f32 {
        let body = self.frame.body.get().0;
        if body > 0.0 { body } else { self.frame.window.get().0 - 300.0 }
    }

    /// Whether a size dragged now is kept (AP-SET-10).
    fn may_save(&self, splitter: crate::chrome::layout::Splitter) -> bool {
        crate::chrome::layout::may_save(splitter, !self.maximized)
    }

    /// The splitter of an xanim's properties panel moved (AP-SHELL-27): its width, saved by this splitter alone.
    pub(crate) fn drag_right(&mut self, width: f32, cx: &mut Context<Self>) {
        use crate::chrome::layout::Splitter;
        if !self.may_save(Splitter::Right) {
            return;
        }
        let (min, max) = crate::chrome::layout::right_limits(self.body_width());
        let width = f64::from(width.clamp(min, max).round());
        if let Some(s) = crate::persist::settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.right_column_width = width));
        }
        self.notify_bench(cx);
    }

    /// The splitter under the preview moved: the preview's height, saved by this splitter alone. The asset list
    /// under it keeps its minimum.
    pub(crate) fn drag_height(&mut self, height: f32, cx: &mut Context<Self>) {
        use crate::chrome::layout::Splitter;
        if !self.may_save(Splitter::PreviewHeight) {
            return;
        }
        let column = self.frame.column.get().1;
        let column = if column > 0.0 { column } else { self.frame.window.get().1 - crate::chrome::layout::TITLE_BAR - crate::chrome::layout::STATUS_BAR };
        let (min, max) = crate::chrome::layout::preview_limits(column, crate::chrome::layout::FILTERS_HEIGHT);
        let height = f64::from(height.clamp(min, max).round());
        if let Some(s) = crate::persist::settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.preview_pane_height = Some(height)));
        }
        self.dock.update(cx, |_, cx| cx.notify());
        self.notify_bench(cx);
    }

    /// The window's stock library, once the install has loaded.
    fn stock_library(&self, cx: &App) -> Option<ap_stock::StockLibrary> {
        let bench = self.bench.upgrade()?;
        let stock = bench.read(cx).stock_ui.stock.clone()?;
        Some(stock.read(cx).library.clone())
    }

    /// Rebuilds the active tab's subjects and shows the chosen one (else the first).
    pub(crate) fn refresh_subjects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Off: no subjects are worked out and no pane is made (the deffile overlays and the loads cost the most).
        if self.off {
            self.subjects.clear();
            self.subject = None;
            return self.set_current(None, cx);
        }
        let (Some(d), Some(active)) = (self.document.clone(), self.active) else {
            self.subjects.clear();
            self.subject = None;
            let locked = self.locked.as_ref().map(|l| l.pane.clone());
            self.set_current(locked, cx);
            return;
        };
        let has = self.has_install(cx);
        let own = self.own_kind(active, cx).map(|o| o.0);
        self.subjects = subjects::subjects_in(d.read(cx), active, has, own);
        let chosen = self.chosen.get(&active).and_then(|r| self.subjects.iter().position(|s| s.record == *r));
        let pick = chosen.or((!self.subjects.is_empty()).then_some(0));
        self.select(pick, window, cx);
    }

    /// The picker chose subject `i` (remembered per tab).
    pub(crate) fn choose(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked.is_some() {
            return;
        }
        if let (Some(active), Some(s)) = (self.active, self.subjects.get(i)) {
            self.chosen.insert(active, s.record);
        }
        self.select(Some(i), window, cx);
    }

    pub(crate) fn set_anim_opener(&mut self, id: RecordId, name: Option<String>, cx: &mut Context<Self>) {
        if let Some(origin) = &name {
            self.anim_openers.insert(id, origin.clone());
        } else {
            self.anim_openers.remove(&id);
        }
        if let Some(pane) = self.own.get(&id) {
            pane.update(cx, |p, cx| p.set_opener(name, cx));
        }
    }

    fn select(&mut self, i: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.subject = i;
        if let Some(l) = &self.locked {
            let pane = l.pane.clone();
            return self.set_current(Some(pane), cx);
        }
        let (Some(s), Some(d), Some(active)) = (i.and_then(|i| self.subjects.get(i)).cloned(), self.document.clone(), self.active) else {
            return self.set_current(None, cx);
        };
        let has = self.has_install(cx);
        let me = cx.entity().downgrade();
        let pane = if s.record == active {
            let Some((kind, stock)) = self.own_kind(active, cx) else { return self.set_current(None, cx) };
            // A pane of another kind (a weapon whose extension went off) goes.
            if self.own.get(&active).is_some_and(|p| p.read(cx).kind != kind) {
                self.own.remove(&active);
            }
            match self.own.get(&active) {
                Some(p) => p.clone(),
                None => {
                    let waiter = if kind == Kind::Weapon { self.new_waiter() } else { 0 };
                    let p = cx.new(|cx| {
                        let mut pane = Pane::new(me, self.shared.clone(), d.clone(), s.record, kind, stock, waiter, window, cx);
                        pane.opener = self.anim_openers.get(&active).cloned();
                        pane
                    });
                    self.own.insert(active, p.clone());
                    p
                }
            }
        } else {
            let Some(kind) = subjects::kind_of(d.read(cx).store.record(s.record).type_name(), has) else { return self.set_current(None, cx) };
            let found = self.cache.iter().position(|(r, _)| *r == s.record).and_then(|i| self.cache.remove(i));
            let entry = match found {
                Some(e) => e,
                None => (s.record, cx.new(|cx| Pane::new(me, self.shared.clone(), d.clone(), s.record, kind, None, 0, window, cx))),
            };
            let pane = entry.1.clone();
            self.cache.push_front(entry);
            self.cache.truncate(SUBJECT_CACHE);
            pane
        };
        self.set_current(Some(pane), cx);
    }

    fn set_current(&mut self, pane: Option<Entity<Pane>>, cx: &mut Context<Self>) {
        let same = pane.as_ref().map(Entity::entity_id) == self.current.as_ref().map(Entity::entity_id);
        if !same && let Some(old) = &self.current {
            old.update(cx, |p, cx| p.detached(cx));
        }
        if !same && let Some(new) = &pane {
            new.update(cx, |p, cx| p.resume(cx));
        }
        self.current = pane;
        self.place(cx);
        self.dock.update(cx, |_, cx| cx.notify());
        if let Some(w) = self.popout {
            let title = self.window_title(cx);
            w.update(cx, |_, window, _| window.set_window_title(&title)).ok();
        }
        cx.notify();
    }

    /// The xanim being edited whose own preview is the current one (AP-PREV-58): its editor's notetracks carry the
    /// transport, so the preview draws no transport rows of its own, docked or popped out.
    fn edited_record(&self, cx: &App) -> Option<RecordId> {
        let pane = self.current.as_ref()?;
        let p = pane.read(cx);
        let own = self.own.get(&p.record).is_some_and(|o| o.entity_id() == pane.entity_id());
        (p.kind == Kind::Anim && Some(p.record) == self.active && own).then_some(p.record)
    }

    /// `record`'s own anim preview is the one showing (docked, in the Preview layout or popped out).
    fn anim_visible(&self, record: RecordId, cx: &App) -> bool {
        let Some(pane) = &self.current else { return false };
        let p = pane.read(cx);
        let own = self.own.get(&record).is_some_and(|o| o.entity_id() == pane.entity_id());
        !self.off && own && p.kind == Kind::Anim && p.record == record
    }

    /// Why `record`'s own anim preview isn't the one showing, when something else is in its place (the lock, the
    /// subject picker, the preview off); `None` when it is showing or has nothing to show (no install).
    fn anim_hidden(&self, record: RecordId, cx: &App) -> Option<String> {
        if self.anim_visible(record, cx) || self.active != Some(record) {
            return None;
        }
        if self.off {
            return Some(ANIM_HIDDEN_OFF.to_owned());
        }
        if let Some(l) = &self.locked {
            return Some(format!("Preview locked to {}", l.name));
        }
        let own = self.subjects.iter().any(|s| s.record == record);
        let shown = self.subject.and_then(|i| self.subjects.get(i)).filter(|s| s.record != record);
        match shown {
            Some(s) if own => Some(format!("Preview shows {}", s.label)),
            _ => None,
        }
    }

    /// Show this animation (the editor's banner): the preview turned on, the lock let go, and `record`'s own preview
    /// chosen over another subject.
    pub(crate) fn show_anim(&mut self, record: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        if self.off {
            self.set_off(false, window, cx);
        }
        let locked_other = self.locked.as_ref().is_some_and(|l| self.own.get(&record).is_none_or(|o| o.entity_id() != l.pane.entity_id()));
        if locked_other {
            self.toggle_lock(window, cx);
        }
        if self.active == Some(record)
            && let Some(i) = self.subjects.iter().position(|s| s.record == record)
            && self.subject != Some(i)
        {
            self.choose(i, window, cx);
        }
        self.notify_bench(cx);
    }

    fn place(&mut self, cx: &mut Context<Self>) {
        let compact = self.edited_record(cx).is_some();
        if let Some(p) = &self.current {
            p.update(cx, |p, cx| {
                if p.compact != compact {
                    p.compact = compact;
                    cx.notify();
                }
            });
        }
    }

    /// The pop-out's title: "<subject> — APEX Preview", else "APEX — Preview".
    pub(crate) fn window_title(&self, cx: &App) -> String {
        match (&self.locked, &self.current) {
            (Some(l), _) => format!("{} — APEX Preview", l.name),
            (None, Some(p)) => format!("{} — APEX Preview", p.read(cx).name),
            _ => "APEX — Preview".into(),
        }
    }

    // ── Lock (AP-PREV-54) ──

    pub(crate) fn locked_name(&self) -> Option<&str> {
        self.locked.as_ref().map(|l| l.name.as_str())
    }

    pub(crate) fn toggle_lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(l) = self.locked.take() {
            l.pane.update(cx, |p, cx| p.set_locked(false, cx));
            // A pane whose tab closed while the lock held it has no owner left: it goes now, not at the next tab change.
            let open = self.bench.upgrade().map(|b| b.read(cx).tabs.open.iter().map(|t| t.id).collect::<Vec<_>>()).unwrap_or_default();
            let id = l.pane.entity_id();
            self.own.retain(|rec, p| p.entity_id() != id || open.contains(rec));
            self.refresh_subjects(window, cx);
            return;
        }
        let Some(pane) = self.current.clone() else { return };
        // A weapon's recoil preview belongs to its tab (AP-PREV-54).
        if pane.read(cx).kind == Kind::Weapon {
            return;
        }
        let name = pane.read(cx).name.to_string();
        // A referenced asset's preview leaves the cache for the lock; a tab's own stays the tab's until it closes.
        self.cache.retain(|(_, p)| p.entity_id() != pane.entity_id());
        pane.update(cx, |p, cx| p.set_locked(true, cx));
        self.locked = Some(Locked { pane: pane.clone(), name });
        self.set_current(Some(pane), cx);
    }

    // ── Shared state ──

    /// Calls `then` with the render data, loading it the first time (off the UI thread).
    pub(crate) fn with_data(&mut self, cx: &mut Context<Self>, then: impl FnOnce(&Loaded, &mut App) + 'static) {
        match &mut self.data {
            DataState::Done(d) => {
                let d = data::gate(d.clone());
                cx.defer(move |cx| then(&d, cx));
            }
            DataState::Loading(waiters, _) => waiters.push(Box::new(then)),
            DataState::Idle => {
                let root = self.document.as_ref().and_then(|d| d.read(cx).root.clone());
                let host_error = ViewportHost::global(cx).and_then(|h| h.status().error);
                let light = self.shared.borrow().light.clone();
                let stock_root = self.stock_library(cx).and_then(|l| l.cache_root());
                let epoch = self.disk_epoch;
                let work = cx.guarded_spawn(move || {
                    let loaded = data::load(root, host_error, light, stock_root);
                    crate::clock::mark("preview: data loaded");
                    loaded
                });
                let task = cx.spawn(async move |hub, cx| {
                    let loaded = work.await.unwrap_or_else(|| Err(text::FAILED.to_owned()));
                    hub.update(cx, |h, cx| {
                        if h.disk_epoch != epoch
                            && let Ok(ready) = &loaded
                        {
                            ready.pd.lookup.invalidate_disk();
                            ready.pd.data.invalidate_disk();
                            ready.pd.cache.clear();
                        }
                        let waiters = match std::mem::replace(&mut h.data, DataState::Done(loaded.clone())) {
                            DataState::Loading(w, _) => w,
                            _ => Vec::new(),
                        };
                        if let Ok(ready) = &loaded
                            && let Some(library) = h.stock_library(cx)
                        {
                            data::watch_stock_caches(&library, &ready.pd.data);
                        }
                        h.sync_overlay(cx);
                        for w in waiters {
                            w(&loaded, cx);
                        }
                    })
                    .ok();
                });
                self.data = DataState::Loading(vec![Box::new(then)], task);
            }
        }
    }

    /// Loads the preview's data in the background once the install and the stock library are in, so the first
    /// preview doesn't wait for the install's GDTs to be read again (issue #1). Nothing while the preview is off.
    pub(crate) fn prewarm(&mut self, cx: &mut Context<Self>) {
        if self.off || !matches!(self.data, DataState::Idle) || !self.has_install(cx) {
            return;
        }
        self.with_data(cx, |_, _| {});
    }

    /// Invalidates preview disk indexes and prepared-model cache after `.gdt` files changed on disk or were saved.
    /// Returns visible panes to reload (called after releasing the `Hub` borrow to avoid re-entrant updates).
    pub(crate) fn disk_gdts_changed(&mut self, reload: bool, cx: &mut Context<Self>) -> Vec<Entity<Pane>> {
        self.disk_epoch = self.disk_epoch.wrapping_add(1);
        self.synced_revision = u64::MAX;
        match &self.data {
            DataState::Idle => {
                if let Some(root) = self.document.as_ref().and_then(|d| d.read(cx).root.clone()) {
                    let _ = ap_render::preview::lookup::OverlayLookup::take_ahead(&root);
                }
            }
            DataState::Done(Ok(ready)) => {
                ready.pd.lookup.invalidate_disk();
                ready.pd.data.invalidate_disk();
                ready.pd.cache.clear();
            }
            DataState::Loading(..) | DataState::Done(Err(_)) => {}
        }
        if !reload {
            return Vec::new();
        }
        let mut to_reload: Vec<Entity<Pane>> = Vec::new();
        if !self.off {
            for p in [self.current.clone(), self.locked.as_ref().map(|l| l.pane.clone())].into_iter().flatten() {
                if !to_reload.iter().any(|existing| existing.entity_id() == p.entity_id()) {
                    to_reload.push(p);
                }
            }
        }
        for p in self.all_panes() {
            if !to_reload.iter().any(|existing| existing.entity_id() == p.entity_id()) {
                p.update(cx, |p, _| p.mark_disk_stale());
            }
        }
        to_reload
    }

    /// Before a load: the overlay of the session's edits, if the store moved since.
    pub(crate) fn sync_overlay(&mut self, cx: &mut Context<Self>) {
        let (Some(d), DataState::Done(Ok(ready))) = (&self.document, &self.data) else { return };
        let store = &d.read(cx).store;
        if store.revision() == self.synced_revision {
            return;
        }
        self.synced_revision = store.revision();
        let mut entries = data::overlay_entries(store);
        // Each changed material's saved twin, for the Saved / Draft comparison (in memory only).
        let twins = saved::twin_entries(store, &entries);
        entries.extend(twins);
        ready.pd.lookup.set(entries);
    }

    /// A handle on the app's one sound output (opened on the first sound).
    pub(crate) fn sound_handle(&mut self) -> SoundHandle {
        self.sound.get_or_insert_with(SoundOutput::system).handle()
    }

    /// The install's sound alias index (made once).
    pub(crate) fn aliases(&mut self, root: &Path) -> Arc<SoundAliasIndex> {
        match &self.aliases {
            Some((r, i)) if r == root => i.clone(),
            _ => {
                let i = Arc::new(SoundAliasIndex::for_install(root));
                self.aliases = Some((root.to_path_buf(), i.clone()));
                i
            }
        }
    }

    /// One lighting state (or SSI) for every preview, saved (AP-PREV-42).
    pub(crate) fn set_light(&mut self, light: Light, cx: &mut Context<Self>) {
        self.shared.borrow_mut().light = light.clone();
        if let Some(s) = crate::persist::settings::get(cx) {
            s.update(cx, |s, _| {
                s.update(|u| match &light {
                    Light::Preset(state) => {
                        u.preview_light_state = format!("{state:?}");
                        u.preview_sky = None;
                    }
                    Light::Ssi(name) => u.preview_sky = Some(name.clone()),
                })
            });
        }
        for p in self.all_panes() {
            p.update(cx, |p, cx| p.light_changed(cx));
        }
        self.options_changed(cx);
    }

    /// A rendering option changed: the hub's views draw again, and so does the header (its … panel shows them).
    fn options_changed(&mut self, cx: &mut Context<Self>) {
        self.dock.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// Sends every preview the options the renderer reads (the output, the white level, the blur, the loader).
    fn push_options(&mut self, cx: &mut Context<Self>) {
        for p in self.all_panes() {
            p.update(cx, |p, cx| {
                p.push_camera(cx);
                cx.notify();
            });
        }
        self.options_changed(cx);
    }

    /// How much the sky is blurred behind the model, 0 to 1, for every preview, saved. The slider calls this as it
    /// is dragged: the file is written a second after the last change (AP-SET-04).
    pub(crate) fn set_skybox_blur(&mut self, amount: f32, cx: &mut Context<Self>) {
        let amount = rendering::blur_amount(amount);
        if amount == self.shared.borrow().skybox_blur {
            return;
        }
        self.shared.borrow_mut().skybox_blur = amount;
        if let Some(s) = crate::persist::settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.preview_skybox_blur = amount));
        }
        self.push_options(cx);
    }

    /// A slow load shows the animated loader, or only its words, for every preview, saved.
    pub(crate) fn set_loader_animated(&mut self, on: bool, cx: &mut Context<Self>) {
        self.shared.borrow_mut().loader_animated = on;
        if let Some(s) = crate::persist::settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.preview_loader_animated = on));
        }
        self.push_options(cx);
    }

    /// HDR where the display has it, or the sRGB picture everywhere, for every preview, saved.
    pub(crate) fn set_sdr_output(&mut self, sdr: bool, cx: &mut Context<Self>) {
        self.shared.borrow_mut().sdr_output = sdr;
        if let Some(s) = crate::persist::settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.preview_sdr_output = sdr));
        }
        self.push_options(cx);
    }

    /// How bright the HDR preview's SDR white is, in nits, for every preview, saved; `None` follows Windows.
    pub(crate) fn set_hdr_white(&mut self, nits: Option<u32>, cx: &mut Context<Self>) {
        self.shared.borrow_mut().hdr_white = nits;
        if let Some(s) = crate::persist::settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.preview_hdr_white = nits));
        }
        self.push_options(cx);
    }

    /// What every material preview is drawn on, saved: each material preview loads again on it.
    pub(crate) fn set_shape(&mut self, shape: PreviewShape, cx: &mut Context<Self>) {
        self.shared.borrow_mut().shape = shape;
        if let Some(s) = crate::persist::settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.preview_shape = Some(format!("{shape:?}"))));
        }
        // Deferred: a reload asks the hub for its data, and the hub is being updated now.
        let panes = self.all_panes();
        cx.defer(move |cx| {
            for p in panes {
                p.update(cx, |p, cx| p.shape_changed(cx));
            }
        });
        self.options_changed(cx);
    }

    /// Scope lenses as in ADS, in every preview of the session.
    pub(crate) fn set_aim_down_sights(&mut self, on: bool, cx: &mut Context<Self>) {
        self.shared.borrow_mut().session.aim_down_sights = on;
        for p in self.all_panes() {
            p.update(cx, |p, cx| {
                p.push_camera(cx);
                cx.notify();
            });
        }
        cx.notify();
    }

    fn all_panes(&self) -> Vec<Entity<Pane>> {
        let mut v: Vec<Entity<Pane>> = self.own.values().cloned().chain(self.cache.iter().map(|(_, p)| p.clone())).collect();
        if let Some(l) = &self.locked {
            v.push(l.pane.clone());
        }
        v
    }

    // ── Layout (AP-PREV-55, -56) ──

    /// ⧉ / Ctrl+Shift+O.
    pub(crate) fn toggle_floating(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.floating && self.maximized {
            self.set_maximized(false, cx);
        }
        let on = !self.floating;
        self.set_floating(on, window, cx);
    }

    fn set_floating(&mut self, on: bool, _window: &mut Window, cx: &mut Context<Self>) {
        self.floating = on;
        if let Some(s) = crate::persist::settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.preview_floating = on));
        }
        let id = self.panel.panel_id(cx);
        if on {
            // The dock's floating window, where the pop-out was last (AP-PREV-55); `dock_options` makes it owned by
            // the main window and routes its keys there.
            let saved = crate::persist::settings::snapshot(cx).preview_window.clone();
            self.in_main(cx, move |d, window, cx| match saved {
                #[allow(clippy::cast_possible_truncation, reason = "window sizes are well inside f32")]
                Some(p) => d.float_rect(id, (p.x as f32, p.y as f32), (p.width as f32, p.height as f32), window, cx),
                None => d.float(id, None, window, cx),
            });
        } else if self.popout.take().is_some() {
            // Deferred to the main window: the key or click that docks it may be running in the pop-out.
            self.in_main(cx, move |d, window, cx| d.dock(id, window, cx));
        }
        self.place(cx);
        self.dock.update(cx, |_, cx| cx.notify());
        cx.notify();
        self.notify_bench(cx);
    }

    /// Runs `f` on the column's dock in the main window, after this update. The main window is looked up then: a
    /// shortcut runs inside the workbench's own update, when the workbench can't be read.
    fn in_main(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut titanium::dock::Dock, &mut Window, &mut Context<titanium::dock::Dock>) + 'static) {
        let (panes, bench) = (self.panes.clone(), self.bench.clone());
        cx.defer(move |cx| {
            let Some(main) = bench.upgrade().map(|b| b.read(cx).chrome.window()) else { return };
            main.update(cx, |_, window, cx| panes.update(cx, |d, cx| f(d, window, cx))).ok();
        });
    }

    /// The pop-out was opened: its handle, for its title and the main window's ownership.
    pub(crate) fn popout_opened(&mut self, window: AnyWindowHandle, cx: &mut Context<Self>) {
        self.popout = Some(window);
        let title = self.window_title(cx);
        window.update(cx, |_, w, _| w.set_window_title(&title)).ok();
    }

    /// The preview pane left a dock. When it left for good (the pop-out's close button closed it), it docks again,
    /// unless the app is closing (AP-PREV-55); a move between the column and the pop-out leaves it shown.
    pub(crate) fn popout_closed(&mut self, cx: &mut Context<Self>) {
        let id = self.panel.panel_id(cx);
        if self.panes.read(cx).is_shown(id, cx) {
            return;
        }
        self.popout = None;
        if self.exiting {
            return;
        }
        let panel = self.panel.clone();
        self.in_main(cx, move |d, window, cx| {
            d.area().update(cx, |a, cx| a.add_panel_view(panel, titanium::dock::DockPlacement::Center, None, window, cx));
        });
        if !self.floating {
            return;
        }
        self.floating = false;
        if let Some(s) = crate::persist::settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.preview_floating = false));
        }
        self.place(cx);
        self.dock.update(cx, |_, cx| cx.notify());
        cx.notify();
        self.notify_bench(cx);
    }

    /// ⤢ / Ctrl+Shift+M: the Preview layout (the left column all preview, and wide), docking a floating preview first.
    pub(crate) fn toggle_maximized(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.floating {
            self.set_floating(false, window, cx);
        }
        let on = !self.maximized;
        self.set_maximized(on, cx);
    }

    fn set_maximized(&mut self, on: bool, cx: &mut Context<Self>) {
        self.maximized = on;
        self.dock.update(cx, |_, cx| cx.notify());
        cx.notify();
        self.notify_bench(cx);
    }

    /// The main window (the pop-out is owned by it, and its shortcuts run in it).
    pub(crate) fn main_window(&self, cx: &App) -> Option<AnyWindowHandle> {
        self.bench.upgrade().map(|b| b.read(cx).chrome.window())
    }

    /// The workbench and its editors lay out again (after the command that may have come from them is done).
    fn notify_bench(&self, cx: &mut Context<Self>) {
        let bench = self.bench.clone();
        cx.defer(move |cx| {
            let Some(b) = bench.upgrade() else { return };
            let editors: Vec<_> = b.read(cx).editors.values().cloned().collect();
            b.update(cx, |_, cx| cx.notify());
            for e in editors {
                e.update(cx, |_, cx| cx.notify());
            }
        });
    }

    /// The current preview, when it's an anim.
    fn current_anim(&self, cx: &App) -> Option<Entity<Pane>> {
        self.current.clone().filter(|p| p.read(cx).kind == Kind::Anim)
    }
}

// ── What the rest of the app calls ───────────────────────────────────────────────────────────────────────────────

/// Runs a preview command (keys, menus, the palette); false when `command` isn't one.
pub fn run(command: Command, window: &mut Window, cx: &mut App) -> bool {
    let Some(hub) = hub(cx) else { return false };
    match command {
        Command::PreviewWindow => hub.update(cx, |h, cx| h.toggle_floating(window, cx)),
        Command::ShowPreview => hub.update(cx, |h, cx| {
            let off = !h.off;
            h.set_off(off, window, cx);
        }),
        Command::MaximizePreview => hub.update(cx, |h, cx| h.toggle_maximized(window, cx)),
        Command::FramePreview => {
            if let Some(p) = hub.read(cx).current.clone() {
                p.update(cx, |p, cx| p.frame(cx));
            }
        }
        Command::CompareSaved => {
            if let Some(p) = hub.read(cx).current.clone() {
                p.update(cx, |p, cx| p.toggle_saved(cx));
            }
        }
        // The recoil preview's commands, from the palette or a menu (AP-CMD-49): Fire is one round there.
        Command::Fire | Command::AimDownSights | Command::ResetRecoil => {
            let Some(p) = hub.read(cx).current.clone().filter(|p| p.read(cx).kind == Kind::Weapon) else { return true };
            p.update(cx, |p, cx| match command {
                Command::Fire => p.fire_once(cx),
                Command::AimDownSights => p.toggle_ads(cx),
                _ => p.reset_recoil(cx),
            });
        }
        Command::PlayPause | Command::PreviousFrame | Command::NextFrame | Command::FirstFrame | Command::LastFrame => {
            let Some(p) = hub.read(cx).current_anim(cx) else { return true };
            p.update(cx, |p, cx| match command {
                Command::PlayPause => p.toggle_play(cx),
                Command::PreviousFrame => p.step(-1, cx),
                Command::NextFrame => p.step(1, cx),
                Command::FirstFrame => p.go_to(false, cx),
                _ => p.go_to(true, cx),
            });
        }
        _ => return false,
    }
    true
}

/// Why a preview command can't act now, as a menu says it; `None` when it can (AP-CMD-05). Its key is let through
/// when it can't, so a Space or an arrow with no preview to act on still reaches the control that has it.
pub fn reason(command: Command, cx: &App) -> Option<&'static str> {
    let hub = hub(cx);
    let current = hub.as_ref().and_then(|h| h.read(cx).current.clone());
    match command {
        Command::PlayPause | Command::PreviousFrame | Command::NextFrame | Command::FirstFrame | Command::LastFrame => {
            hub.as_ref().and_then(|h| h.read(cx).current_anim(cx)).is_none().then_some("Needs an anim preview")
        }
        Command::FramePreview => current.is_none().then_some("Needs a preview"),
        Command::CompareSaved => (!current.is_some_and(|p| p.read(cx).compares())).then_some("Needs a material preview with unsaved changes"),
        // Fire and Reset need a simulation to act on; aiming down sights moves the pose without one.
        Command::AimDownSights => {
            (!current.is_some_and(|p| p.read(cx).kind == Kind::Weapon)).then_some("Needs a recoil preview")
        }
        Command::Fire | Command::ResetRecoil => {
            (!current.is_some_and(|p| p.read(cx).recoil.as_ref().is_some_and(|r| r.can_fire)))
                .then_some("Needs a recoil simulation")
        }
        _ => None,
    }
}

/// The Preview layout is on: the left column is all preview, the asset list and the Filters tucked away.
pub fn maximized(cx: &App) -> bool {
    hub(cx).is_some_and(|h| h.read(cx).maximized)
}

/// Menu check marks for the preview's toggles.
pub fn checked(command: Command, cx: &App) -> Option<bool> {
    let h = hub(cx)?;
    match command {
        Command::MaximizePreview => Some(h.read(cx).maximized),
        Command::PreviewWindow => Some(h.read(cx).floating),
        Command::ShowPreview => Some(!h.read(cx).off),
        Command::CompareSaved => h.read(cx).current.as_ref().map(|p| p.read(cx).shows_saved()),
        Command::AimDownSights => h.read(cx).current.as_ref().and_then(|p| p.read(cx).recoil.as_ref().map(|r| r.driver.aim_down_sights())),
        _ => None,
    }
}

/// What the left column's Preview row holds.
pub enum Docked {
    /// The preview's pane: its header over the render, or over a line saying why there is nothing to show.
    Pane(AnyElement),
    /// The preview is in its own window: the row is gone and the asset list has the room.
    Floating,
}

/// The Preview row of the left column. It is there from the first frame, whatever has loaded.
pub fn docked(cx: &App) -> Docked {
    let Some(h) = hub(cx) else { return Docked::Pane(vstack().into_any_element()) };
    let hub = h.read(cx);
    if hub.floating {
        return Docked::Floating;
    }
    // The column's dock draws the pane in whatever room the row gives it.
    Docked::Pane(Card::new().flat().holed().grow().child(hub.panes.read(cx).area().clone()).into_any_element())
}

/// The preview is switched off: its row folds to the header that says so.
pub fn is_off(cx: &App) -> bool {
    hub(cx).is_some_and(|h| h.read(cx).off)
}

/// The viewhands an xanim's preview draws because its `previewModel` names none, and where they came from ("your
/// default", "handModel of x"): the xanim editor's Model field shows them as its hint.
pub fn hands_in_use(record: RecordId, cx: &App) -> Option<(String, String)> {
    let hub = hub(cx)?;
    let pane = hub.read(cx).own.get(&record)?.clone();
    pane.read(cx).hands_in_use.clone()
}

/// `record`'s own anim preview is actually showing: the current preview, docked, in the Preview layout or popped
/// out, and not switched off. False while the lock holds another asset or the picker shows another subject (its
/// playback is hidden then).
pub fn anim_is_visible(record: RecordId, cx: &App) -> bool {
    hub(cx).is_some_and(|h| h.read(cx).anim_visible(record, cx))
}

/// Why an xanim's own preview isn't showing while its tab is active ("Preview locked to …", "Preview is off", "Preview
/// shows …"), for the editor's Show this animation banner; `None` when it is showing, or there is nothing to show.
pub fn anim_hidden(record: RecordId, cx: &App) -> Option<String> {
    hub(cx).and_then(|h| h.read(cx).anim_hidden(record, cx))
}

/// Show this animation: `record`'s own preview takes the preview's place (the preview on, the lock let go, the
/// picker on it).
pub fn show_anim(record: RecordId, window: &mut Window, cx: &mut App) {
    if let Some(h) = hub(cx) {
        h.update(cx, |h, cx| h.show_anim(record, window, cx));
    }
}

// ── The window's layout, as the preview's splitters need it (AP-SHELL-25 to -28) ────────────────────────────────

/// The window drew: how wide the left column was drawn, and the window's size.
pub fn note_layout(width: f32, window: (f32, f32), cx: &App) {
    if let Some(h) = hub(cx) {
        let frame = &h.read(cx).frame;
        frame.width.set(width);
        frame.window.set(window);
    }
}

/// The cell an xanim's editor measures the card body into.
pub fn body_cell(cx: &App) -> Option<titanium::workspace::Size> {
    Some(hub(cx)?.read(cx).frame.body.clone())
}

/// The cell the window measures the left column into.
pub fn column_cell(cx: &App) -> Option<titanium::workspace::Size> {
    Some(hub(cx)?.read(cx).frame.column.clone())
}

/// The docked preview's height as asked for (the saved one, else 16:9 of the column).
pub fn preview_height(cx: &App) -> f32 {
    hub(cx).map_or(273.0, |h| h.read(cx).preview_height(cx))
}

/// Something is showing in the dock (so there is a preview to size).
pub fn has_preview(cx: &App) -> bool {
    hub(cx).is_some_and(|h| h.read(cx).current.is_some())
}

/// The splitter of an xanim's properties panel moved to `width`.
pub fn drag_right(width: f32, cx: &mut App) {
    if let Some(h) = hub(cx) {
        h.update(cx, |h, cx| h.drag_right(width, cx));
    }
}

/// The splitter under the preview moved to `height`.
pub fn drag_height(height: f32, cx: &mut App) {
    if let Some(h) = hub(cx) {
        h.update(cx, |h, cx| h.drag_height(height, cx));
    }
}

/// One or more `.gdt` files changed on disk or were saved: invalidate preview disk caches (and reload visible previews
/// for external changes).
pub fn disk_gdts_changed(reload: bool, cx: &mut App) {
    let Some(hub) = hub(cx) else { return };
    let panes = hub.update(cx, |h, cx| h.disk_gdts_changed(reload, cx));
    for pane in panes {
        pane.update(cx, |p, cx| p.reload(cx));
    }
}

/// The install's GDTs are in: the preview's own scan of them starts (`data::warm_ahead`).
pub fn warm_data_ahead(root: std::path::PathBuf) {
    data::warm_ahead(root);
}

/// The install and the stock library are in: the preview's data loads in the background.
pub fn prewarm(cx: &mut App) {
    if let Some(h) = hub(cx) {
        h.update(cx, Hub::prewarm);
    }
}

/// Back to the Edit layout (Ctrl+Shift+B from the Preview layout, AP-CMD-36).
pub fn leave_maximized(cx: &mut App) {
    if let Some(h) = hub(cx) {
        h.update(cx, |h, cx| {
            if h.maximized {
                h.set_maximized(false, cx);
            }
        });
    }
}

/// The keyboard is in the preview (F6, AP-WIN-17).
pub fn preview_has_focus(window: &Window, cx: &App) -> bool {
    hub(cx).and_then(|h| h.read(cx).current.clone()).is_some_and(|p| p.read(cx).focus_root.contains_focused(window, cx))
}

/// F6 into the preview; false when there is none to take it.
pub fn focus_preview(window: &mut Window, cx: &mut App) -> bool {
    let Some(pane) = hub(cx).and_then(|h| h.read(cx).current.clone()) else { return false };
    let focus = pane.read(cx).focus_root.clone();
    focus.focus(window, cx);
    true
}

