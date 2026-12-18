//! A Titanium window with one 3D viewport showing a model from the install, for checking the host by hand:
//! `cargo run -p ap-render --example preview -- [xmodel | material:<name>]`.
//!
//! Left drag orbits, right or middle drag pans, Alt + right drag zooms, the wheel zooms, Shift or Ctrl + left drag
//! turns the sun, F frames the model again. The light states sit over the viewport (UI composited over the 3D), and
//! the status line shows the renderer's numbers. Reads APEX_BO3_ROOT (default: the Steam path), read only; Apex's
//! cache goes to a temp folder; APEX_TOOLSGFX_CACHE=ape-only keeps to APE's caches. A chase probe starts too, so `chase capture` can grab the window with its viewport.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use anyhow::Result;
use ap_render::assets::shapes::preview_sphere;
use ap_render::assets::{ModelOptions, PreparedModel, prepare_meshes, prepare_model};
use ap_render::camera::OrbitCamera;
use ap_render::data::{DataOptions, RenderData};
use ap_render::environment::Environment;
use ap_render::renderer::{PreviewRenderer, SharedStats};
use ap_render_data::lighting::PreviewLightState;
use gpui_kit::{
    App, AppContext as _, Context, FocusHandle, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Render, SharedString, Styled as _, Window, div, px,
};
use titanium::controls::Segmented;
use titanium::holes::{hole_window_options, open_hole_window};
use titanium::shell::TitleBar;
use titanium::theme::{Surface, Theme, ThemeId};
use viewport::{HostOptions, ViewportHandle, ViewportHost, ViewportInput, ViewportInputKind, viewport};

const DEFAULT_ASSET: &str = "wpn_t7_zmb_perk_bottle_phd_world";

/// What the window shows: loading, the viewport, or why it couldn't.
enum Shown {
    Loading,
    Ready { handle: ViewportHandle<PreviewRenderer>, model: Arc<PreparedModel>, stats: SharedStats },
    Failed(String),
}

struct Preview {
    asset: String,
    shown: Shown,
    orbit: OrbitCamera,
    light: usize,
    focus: FocusHandle,
}

fn install_root() -> PathBuf {
    std::env::var_os("APEX_BO3_ROOT").map_or_else(|| PathBuf::from(r"I:\SteamLibrary\steamapps\common\Call of Duty Black Ops III"), PathBuf::from)
}

/// The slow part, off the UI thread: the install's data, the lighting and the model.
fn load(asset: &str) -> Result<(Arc<Environment>, Arc<PreparedModel>)> {
    let cache = std::env::temp_dir().join("ap-render-preview-cache");
    let data = Arc::new(RenderData::open(&install_root(), DataOptions { apex_cache_root: Some(cache), ..DataOptions::default() })?);
    let env = Arc::new(Environment::load(data.clone())?);
    let options = ModelOptions { skip_broken_materials: true, ..ModelOptions::default() };
    let model = match asset.strip_prefix("material:") {
        Some(material) => prepare_meshes(
            &data,
            material,
            vec![preview_sphere(material)],
            None,
            &ModelOptions { decal_underlay: true, ..options },
        )?,
        None => prepare_model(&data, asset, &options)?,
    };
    Ok((env, Arc::new(model)))
}

impl Preview {
    fn new(asset: String, cx: &mut Context<'_, Self>) -> Preview {
        let work = asset.clone();
        let loading = cx.background_spawn(async move {
            // The converters can panic on odd sources; that must not take the window down.
            catch_unwind(AssertUnwindSafe(|| load(&work))).unwrap_or_else(|panic| {
                let why = panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()));
                Err(anyhow::anyhow!("loading panicked: {}", why.unwrap_or_default()))
            })
        });
        cx.spawn(async move |this, cx| {
            let loaded = loading.await;
            this.update(cx, |p, cx| p.loaded(loaded, cx)).ok();
        })
        .detach();
        // The status line follows the renderer's numbers.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        Preview { asset, shown: Shown::Loading, orbit: OrbitCamera::default(), light: 0, focus: cx.focus_handle() }
    }

    fn loaded(&mut self, loaded: Result<(Arc<Environment>, Arc<PreparedModel>)>, cx: &mut Context<'_, Self>) {
        let (env, model) = match loaded {
            Ok(l) => l,
            Err(e) => {
                self.shown = Shown::Failed(format!("{e:#}"));
                cx.notify();
                return;
            }
        };
        let Some(host) = ViewportHost::global(cx) else { return };
        let (min, max) = model.bounds();
        self.orbit = OrbitCamera::framed([min.x, min.y, min.z], [max.x, max.y, max.z]);
        let stats = SharedStats::default();
        let (shown_model, shared, camera) = (model.clone(), stats.clone(), self.orbit.camera());
        let handle = host.add(move || {
            let mut r = PreviewRenderer::new(env);
            r.model = Some(shown_model);
            r.camera = camera;
            r.stats = shared;
            r
        });
        // The renderer wakes the viewport when a skybox it waited for arrives, without keeping it alive.
        let waker = handle.redraw_waker();
        handle.update(move |r| r.waker = Some(waker));
        self.shown = Shown::Ready { handle, model, stats };
        cx.notify();
    }

    fn push_camera(&self) {
        if let Shown::Ready { handle, .. } = &self.shown {
            let (camera, sun_pitch, sun_yaw) = (self.orbit.camera(), self.orbit.sun_pitch, self.orbit.sun_yaw);
            handle.update(move |r| {
                r.camera = camera;
                r.sun_pitch = sun_pitch;
                r.sun_yaw = sun_yaw;
            });
        }
    }

    fn input(&mut self, e: &ViewportInput, cx: &mut Context<'_, Self>) {
        let m = e.modifiers;
        match &e.kind {
            ViewportInputKind::Move { delta, dragging: Some(button) } => {
                let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
                match button {
                    MouseButton::Left if m.shift || m.control => self.orbit.drag_sun(dx, dy, None),
                    MouseButton::Left => self.orbit.orbit(dx, dy),
                    MouseButton::Right if m.alt => self.orbit.drag_zoom(dy),
                    MouseButton::Right | MouseButton::Middle => self.orbit.pan(dx, dy),
                    _ => return,
                }
            }
            ViewportInputKind::Wheel { lines, .. } => self.orbit.wheel(*lines),
            ViewportInputKind::Key(k) if k.keystroke.key == "f" => {
                if let Shown::Ready { model, .. } = &self.shown {
                    let (min, max) = model.bounds();
                    self.orbit = OrbitCamera::framed([min.x, min.y, min.z], [max.x, max.y, max.z]);
                }
            }
            _ => return,
        }
        self.push_camera();
        cx.notify();
    }

    fn set_light(&mut self, i: usize, cx: &mut Context<'_, Self>) {
        self.light = i;
        let state = PreviewLightState::ALL[i];
        if let Shown::Ready { handle, .. } = &self.shown {
            handle.update(move |r| r.light = ap_render::environment::Light::Preset(state));
        }
        cx.notify();
    }

    fn status(&self) -> String {
        match &self.shown {
            Shown::Loading => format!("Loading {}…", self.asset),
            Shown::Failed(e) => format!("{}: {e}", self.asset),
            Shown::Ready { stats, model, .. } => {
                let s = stats.lock().unwrap_or_else(PoisonError::into_inner).clone();
                let gpu = if s.gpu_ms.is_nan() { "–".to_owned() } else { format!("{:.2} ms", s.gpu_ms) };
                let error = s.model_error.map(|e| format!("  ·  {e}")).unwrap_or_default();
                format!(
                    "{}  ·  LOD{} {} tris  ·  {}×{}  ·  CPU {:.2} ms, GPU {gpu}  ·  frame {}  ·  {}  ·  {} warnings{error}",
                    model.name, s.lod, s.triangles, s.width, s.height, s.cpu_ms, s.frames, s.adapter, model.warnings.len()
                )
            }
        }
    }
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let (card, fg, muted) = (theme.surface_color(Surface::Card).hsla(), theme.palette.fg.hsla(), theme.palette.muted.hsla());
        let states: Vec<SharedString> = PreviewLightState::ALL.iter().map(|s| format!("{s:?}").into()).collect();
        let picker = Segmented::new("light", "Light", states, self.light).compact().on_pick({
            let this = cx.entity();
            move |i, _, cx| this.update(cx, |p, cx| p.set_light(i, cx))
        });
        let body = match &self.shown {
            Shown::Ready { handle, .. } => {
                let this = cx.entity();
                div()
                    .relative()
                    .size_full()
                    .child(viewport(handle).focus(&self.focus).on_input(move |e, _, cx| this.update(cx, |p, cx| p.input(e, cx))))
                    // Over the 3D: composited above the viewport's swap chain.
                    .child(div().absolute().top(px(8.)).left(px(8.)).occlude().p(px(4.)).rounded(px(6.)).bg(card).child(picker))
                    .into_any_element()
            }
            _ => div().size_full().flex().items_center().justify_center().text_color(muted).child(self.status()).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .text_color(fg)
            .child(TitleBar::new().left(div().text_sm().child(format!("ap-render preview: {}", self.asset))))
            .child(div().flex_1().min_h_0().child(body))
            .child(div().h(px(24.)).px(px(8.)).flex().items_center().bg(card).text_xs().text_color(muted).child(self.status()))
    }
}

fn main() {
    let asset = std::env::args().nth(1).unwrap_or_else(|| DEFAULT_ASSET.to_owned());
    winx::dll_dirs::harden_dll_search().ok();
    titanium::app::application().run(move |cx: &mut App| {
        titanium::init(ThemeId::default(), cx);
        let host = ViewportHost::start(HostOptions { thread_name: "ap-render-preview".into(), ..HostOptions::default() });
        host.set_global(cx);
        let options = hole_window_options(None, cx);
        let opening = open_hole_window(options, cx, move |_, cx| cx.new(|cx| Preview::new(asset, cx)));
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                if let Some(host) = ViewportHost::global(cx) {
                    host.shutdown();
                }
                cx.quit();
            }
        })
        .detach();
        // The window opens asynchronously; the Chase probe attaches once it is open.
        cx.spawn(async move |cx| {
            if let Ok((window, _)) = opening.await {
                cx.update(|cx| {
                    let host = chase::probe::Host { set: Box::new(|key, _, _, _| Err(format!("unknown setting {key}"))) };
                    chase::probe::start(window, "preview", host, cx).ok();
                });
            }
        })
        .detach();
    });
}
