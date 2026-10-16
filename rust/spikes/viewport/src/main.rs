//! Viewport spike: a D3D11 scene inside a GPUI window, under GPUI's UI. See gfx.rs for how, and README.md for what
//! it showed.
//!
//! The window clears transparent and the UI paints every region itself except the viewport, which leaves a hole.
//! The 3D sits in a composition layer under GPUI's, so menus, popovers, tooltips and dialogs draw over it for free.

#![allow(unsafe_code)]

mod gfx;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{
    Bounds, DispatchPhase, Hitbox, HitboxBehavior, InteractiveElement as _, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, ScrollWheelEvent, Styled as _, canvas, div, px,
};
use titanium::prelude::*;

/// One viewport the UI shows: its id on the render thread and the drag in progress over it.
struct Viewport {
    gfx: gfx::Gfx,
    id: u64,
    drag: Rc<Cell<Option<(MouseButton, Point<Pixels>)>>>,
}

impl Viewport {
    fn new(gfx: &gfx::Gfx, side: u32) -> Viewport {
        Viewport { gfx: gfx.clone(), id: gfx.add(side), drag: Rc::new(Cell::new(None)) }
    }

    /// The hole the 3D shows through, and the mouse handling for its camera.
    fn element(&self) -> impl IntoElement {
        let (gfx, id, drag) = (self.gfx.clone(), self.id, self.drag.clone());
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds: Bounds<Pixels>, hitbox: Hitbox, window, _| {
                let scale = window.scale_factor();
                let hwnd = hwnd_of(window);
                let rect = gfx::Rect {
                    x: (f32::from(bounds.origin.x) * scale).round() as i32,
                    y: (f32::from(bounds.origin.y) * scale).round() as i32,
                    w: (f32::from(bounds.size.width) * scale).round() as u32,
                    h: (f32::from(bounds.size.height) * scale).round() as u32,
                };
                gfx.update(id, |v| {
                    v.hwnd = hwnd;
                    v.rect = Some(rect);
                });
                {
                    let (drag, hitbox) = (drag.clone(), hitbox.clone());
                    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, _| {
                        if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                            drag.set(Some((e.button, e.position)));
                        }
                    });
                }
                {
                    let (drag, gfx) = (drag.clone(), gfx.clone());
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, _| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        let Some((button, last)) = drag.get() else { return };
                        if e.pressed_button.is_none() {
                            drag.set(None);
                            return;
                        }
                        let (dx, dy) = (f32::from(e.position.x - last.x), f32::from(e.position.y - last.y));
                        drag.set(Some((button, e.position)));
                        gfx.update(id, |v| match button {
                            MouseButton::Left => v.camera.orbit(dx, dy),
                            _ => v.camera.pan(dx, dy),
                        });
                    });
                }
                {
                    let drag = drag.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, _, _, _| drag.set(None));
                }
                window.on_mouse_event(move |e: &ScrollWheelEvent, phase, window, _| {
                    if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                        let steps = f32::from(e.delta.pixel_delta(px(40.)).y) / 40.;
                        gfx.update(id, |v| v.camera.zoom(steps));
                    }
                });
            },
        )
        .size_full()
    }
}

impl Drop for Viewport {
    fn drop(&mut self) {
        self.gfx.remove(self.id);
    }
}

fn hwnd_of(window: &Window) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

struct Spike {
    gfx: gfx::Gfx,
    main: Viewport,
    second: Option<Viewport>,
    menu_bar: Entity<MenuBarState>,
    continuous: bool,
    side: u32,
    renders: u64,
    ui_fps: f32,
    since: (Instant, u64),
    _tick: Task<()>,
}

impl Spike {
    fn new(gfx: gfx::Gfx, cx: &mut Context<Self>) -> Self {
        // Refresh the stats twice a second.
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Spike {
            main: Viewport::new(&gfx, 100),
            second: None,
            menu_bar: MenuBarState::new(cx),
            continuous: false,
            side: 100,
            renders: 0,
            ui_fps: 0.,
            since: (Instant::now(), 0),
            gfx,
            _tick: tick,
        }
    }

    fn each_view(&self, f: impl Fn(&mut gfx::ViewRequest)) {
        for v in std::iter::once(&self.main).chain(self.second.as_ref()) {
            self.gfx.update(v.id, &f);
        }
    }

    fn set_continuous(&mut self, on: bool) {
        self.continuous = on;
        self.each_view(|v| v.continuous = on);
    }

    fn set_side(&mut self, side: u32) {
        self.side = side;
        self.each_view(|v| v.side = side);
    }

    fn menus(&self, cx: &mut Context<Self>) -> MenuBar {
        let this = cx.entity();
        let act = |f: fn(&mut Spike, &mut Window, &mut Context<Spike>)| {
            let this = this.clone();
            move |window: &mut Window, cx: &mut App| this.update(cx, |s, cx| { f(s, window, cx); cx.notify(); })
        };
        let file = vec![
            MenuEntry::item("Show a dialog", act(|_, window, cx| {
                titanium::overlay::message(window, cx, "Over the viewport", "The dialog, its scrim and its shadow all draw over the 3D.");
            })),
            MenuEntry::item("Pop out a viewport window", act(|s, _, cx| open_pop_out(s.gfx.clone(), s.side, cx))),
            MenuEntry::Separator,
            MenuEntry::item("Quit", act(|s, _, cx| {
                s.gfx.quit();
                cx.quit();
            })),
        ];
        let mut view = vec![
            MenuEntry::item("Animate (draw every vsync)", act(|s, _, _| s.set_continuous(!s.continuous))).checked(self.continuous),
            MenuEntry::item("Second viewport", act(|s, _, _| {
                s.second = match s.second.take() {
                    Some(_) => None,
                    None => {
                        let v = Viewport::new(&s.gfx, s.side);
                        s.gfx.update(v.id, |r| r.continuous = s.continuous);
                        Some(v)
                    }
                };
            }))
            .checked(self.second.is_some()),
            MenuEntry::Separator,
        ];
        for (label, side) in [("50 × 50 cubes", 50), ("100 × 100 cubes", 100), ("300 × 300 cubes", 300), ("700 × 700 cubes", 700)] {
            let this = this.clone();
            view.push(
                MenuEntry::item(label, move |_, cx| this.update(cx, |s, cx| { s.set_side(side); cx.notify(); }))
                    .checked(self.side == side),
            );
        }
        MenuBar::new("menu-bar").state(&self.menu_bar).menu("File", file).menu("View", view).menu(
            "Help",
            vec![MenuEntry::item("About", |window, cx| {
                titanium::overlay::message(window, cx, "Viewport spike", "D3D11 under GPUI through DirectComposition.");
            })],
        )
    }
}

fn stats_line(gfx: &gfx::Gfx, v: &Viewport) -> String {
    let s = gfx.stats(v.id);
    format!(
        "{}×{} · {:.0} fps · {:.2} ms CPU · {:.1} ms request→present · {} frames",
        s.size.0, s.size.1, s.fps, s.cpu_ms, s.latency_ms, s.frames
    )
}

/// Chips over the viewport, as Apex's preview has (Lighting menu, Frame button with a tooltip, a stats pill).
fn overlays(id: &'static str, stats: String, gfx: &gfx::Gfx, v: &Viewport, cx: &App) -> impl IntoElement {
    let card = Theme::get(cx).surface_color(Surface::Card).hsla();
    let (gfx, vid) = (gfx.clone(), v.id);
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .id(SharedString::from(format!("{id}-chips")))
                .occlude()
                .absolute()
                .top(px(8.))
                .left(px(8.))
                .flex()
                .gap(px(6.))
                .child(MenuButton::new(SharedString::from(format!("{id}-lighting")), "Lighting", vec![
                    MenuEntry::item("Neutral", |_, _| {}).checked(true),
                    MenuEntry::item("Sunset", |_, _| {}),
                    MenuEntry::item("Night", |_, _| {}),
                    MenuEntry::item("Overcast", |_, _| {}),
                ]))
                .child(
                    Button::new(SharedString::from(format!("{id}-frame")), "Frame")
                        .tooltip("Frame the model (F)")
                        .on_click(move |_, _, _| gfx.update(vid, |r| r.camera = gfx::Camera::default())),
                ),
        )
        .child(
            div()
                .absolute()
                .bottom(px(8.))
                .left(px(8.))
                .px(px(8.))
                .py(px(3.))
                .rounded(px(6.))
                .bg(card.opacity(0.85))
                .child(text(Text::Mono, stats)),
        )
}

impl Render for Spike {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let elapsed = self.since.0.elapsed().as_secs_f32();
        if elapsed >= 1. {
            self.ui_fps = (self.renders - self.since.1) as f32 / elapsed;
            self.since = (Instant::now(), self.renders);
        }
        let theme = Theme::get(cx);
        let base = theme.surface_color(Surface::Base).hsla();
        let card = theme.surface_color(Surface::Card).hsla();
        let border = theme.palette.border.hsla();

        let main = div().relative().size_full().child(self.main.element()).child(overlays(
            "main",
            stats_line(&self.gfx, &self.main),
            &self.gfx,
            &self.main,
            cx,
        ));
        let centre = match &self.second {
            Some(second) => VerticalSplit::new(
                "views",
                main,
                div().relative().size_full().child(second.element()).child(overlays(
                    "second",
                    stats_line(&self.gfx, second),
                    &self.gfx,
                    second,
                    cx,
                )),
                420.,
            )
            .into_any_element(),
            None => main.into_any_element(),
        };
        let side_panel = |id: &'static str, title: &'static str, width: f32, rows: Vec<&'static str>| {
            div()
                .id(id)
                .w(px(width))
                .h_full()
                .flex_none()
                .bg(card)
                .border_color(border)
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(text(Text::BodyStrong, title))
                .children(rows.into_iter().enumerate().map(|(i, r)| {
                    Button::new(SharedString::from(format!("{id}-{i}")), r).kind(ButtonKind::Ghost).tooltip(format!("{r} (a tooltip that runs over the viewport)"))
                }))
        };
        let error = self.gfx.error();
        let status = match error {
            Some(e) => format!("Render thread failed: {e}"),
            None => {
                let (adapter, hz) = self.gfx.adapter();
                format!("UI {:.0} renders/s · scale {:.2} · {adapter} · compositor {hz:.0} Hz", self.ui_fps, window.scale_factor())
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().bg(base).child(TitleBar::new().left(self.menus(cx))))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(side_panel("assets", "Assets", 240., vec!["vm_ar_standard", "wpn_t7_ar_standard", "c_zom_dlc_body", "p7_crate_wood"]).border_r_1())
                    .child(div().flex_1().min_w_0().h_full().child(centre))
                    .child(side_panel("props", "Properties", 300., vec!["Model", "Material", "Skin", "LOD 0"]).border_l_1()),
            )
            .child(div().bg(base).child(StatusBar::new().message(status)))
    }
}

/// A second OS window holding one viewport (Apex's pop-out preview).
struct PopOut {
    view: Viewport,
    gfx: gfx::Gfx,
}

impl Render for PopOut {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = Theme::get(cx).surface_color(Surface::Base).hsla();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().bg(base).child(TitleBar::new().left(text(Text::BodyStrong, "Preview"))))
            .child(div().relative().flex_1().min_h_0().child(self.view.element()).child(overlays(
                "pop",
                stats_line(&self.gfx, &self.view),
                &self.gfx,
                &self.view,
                cx,
            )))
    }
}

fn open_pop_out(gfx: gfx::Gfx, side: u32, cx: &mut App) {
    let mut options = window_options(false, None, cx);
    options.window_background = gpui_kit::WindowBackgroundAppearance::Transparent;
    titanium::app::open_window(options, cx, move |_, cx| {
        cx.new(|_| PopOut { view: Viewport::new(&gfx, side), gfx: gfx.clone() })
    })
    .ok();
}

fn main() {
    let gfx = gfx::Gfx::start();
    titanium::app::application().run(move |cx: &mut App| {
        titanium::init(ThemeId::Graphite, cx);
        // The kit's root paints the window background; leave it clear so the viewport's hole stays a hole. Every
        // other region paints its own surface.
        gpui_kit::component::Theme::global_mut(cx).tokens.background = gpui_kit::transparent_black().into();
        let mut options = window_options(false, None, cx);
        options.window_background = gpui_kit::WindowBackgroundAppearance::Transparent;
        options.window_bounds =
            Some(gpui_kit::WindowBounds::Windowed(Bounds::centered(None, gpui_kit::size(px(1400.), px(900.)), cx)));
        let gfx = gfx.clone();
        if let Ok((window, spike)) = titanium::app::open_window(options, cx, move |_, cx| cx.new(|cx| Spike::new(gfx, cx))) {
            probe(window, spike, cx);
        }
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
    });
}

/// Chase's probe, with `chase set` verbs for the spike:
///   set stats main|second       the viewport's frame stats
///   set view animate|still      every vsync, or on demand
///   set view cubes:N            N × N cubes
///   set view second|popout      a second viewport in a split, or a pop-out window
///   set camera spin:N           N orbit steps of 4 px, one per call to the render thread, timed
fn probe(window: gpui_kit::AnyWindowHandle, spike: Entity<Spike>, cx: &mut App) {
    let host = chase::probe::Host {
        set: Box::new(move |key, value, _window, cx| match (key, value) {
            ("stats", "adapter") => {
                let (gfx, _) = spike.read_with(cx, |s, _| (s.gfx.clone(), ()));
                let (a, hz) = gfx.adapter();
                Ok(format!("{a} · compositor {hz:.1} Hz"))
            }
            ("stats", which) => spike.update(cx, |s, _| {
                let v = if which == "second" { s.second.as_ref() } else { Some(&s.main) };
                v.map(|v| stats_line(&s.gfx, v)).ok_or_else(|| "no such viewport".to_string())
            }),
            ("view", "animate" | "still") => {
                spike.update(cx, |s, cx| { s.set_continuous(value == "animate"); cx.notify(); });
                Ok(format!("view {value}"))
            }
            ("view", "second") => {
                spike.update(cx, |s, cx| {
                    s.second = match s.second.take() { Some(_) => None, None => Some(Viewport::new(&s.gfx, s.side)) };
                    cx.notify();
                });
                Ok("toggled the second viewport".into())
            }
            ("view", "popout") => {
                let (gfx, side) = spike.read_with(cx, |s, _| (s.gfx.clone(), s.side));
                open_pop_out(gfx, side, cx);
                Ok("popped out".into())
            }
            ("view", v) if v.starts_with("cubes:") => {
                let n: u32 = v[6..].parse().map_err(|_| "cubes:N".to_string())?;
                spike.update(cx, |s, cx| { s.set_side(n); cx.notify(); });
                Ok(format!("{n} × {n} cubes"))
            }
            ("camera", v) if v.starts_with("spin:") => {
                let n: u32 = v[5..].parse().map_err(|_| "spin:N".to_string())?;
                let (gfx, id) = spike.read_with(cx, |s, _| (s.gfx.clone(), s.main.id));
                let before = gfx.stats(id).frames;
                let t = Instant::now();
                for _ in 0..n {
                    gfx.update(id, |r| r.camera.orbit(4., 0.));
                    std::thread::sleep(Duration::from_millis(16));
                }
                std::thread::sleep(Duration::from_millis(50));
                let after = gfx.stats(id);
                Ok(format!("{n} steps in {:.0} ms → {} frames; {}", t.elapsed().as_secs_f32() * 1000., after.frames - before, stats_line(&gfx, &spike.read(cx).main)))
            }
            _ => Err(format!("unknown: {key} {value}")),
        }),
    };
    chase::probe::start(window, "app", host, cx).ok();
}
