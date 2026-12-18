//! What Apex's notetracks editor draws for timing (app-specific): [`NoteRuler`], the whole clip at once with a tick
//! on every occupied frame and a count where several actions share one; and [`FrameCells`], a single line of
//! frame-sized cells for the precise moves the ruler is too coarse for.
//!
//! Both are draw-only, as [`titanium::notes::NoteLanes`] is: the app lays them out (pure functions of the notes and the
//! width, tested without a window) and hands over a scene; the pointer comes back in the control's own coordinates,
//! and keys as [`LaneKey`].

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    App, Bounds, DispatchPhase, ElementId, Entity, FocusHandle, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, TextAlign, TextRun, Window, canvas, div, fill, point, px, quad, size,
};

use titanium::color::Oklch;
use titanium::menu::MenuEntry;
use titanium::notes::{LaneKey, LanesPointer, LanesScene, NoteLanes};
use titanium::theme::{Palette, Theme};
use titanium::tokens::Text;

/// The ruler's height: the frame labels, the axis the ticks stand on, and a line of counts under it.
pub const RULER_HEIGHT: f32 = 58.;
/// The ruler's inset either side, so the first and last frames' ticks and labels stay inside.
pub const RULER_PAD: f32 = 14.;
/// Where the axis band sits in the ruler, and how tall it is.
pub const AXIS_TOP: f32 = 20.;
pub const AXIS_HEIGHT: f32 = 16.;
/// Where the count badges sit, and how tall they are.
pub const COUNT_TOP: f32 = 40.;
pub const COUNT_HEIGHT: f32 = 15.;
/// The frame cells' height.
pub const CELLS_HEIGHT: f32 = 32.;

/// The text the ruler's labels and counts use.
const RULER_TEXT: Text = Text::Caption;
const CELL_TEXT: Text = Text::MonoSmall;

/// How wide `text` draws in `style`.
fn text_width(text: &str, style: Text, window: &Window) -> f32 {
    if text.is_empty() {
        return 0.;
    }
    let size = px(style.size_px());
    let font = gpui_kit::font(style.family());
    let run = TextRun { len: text.len(), font, color: Hsla::default(), background_color: None, underline: None, strikethrough: None };
    f32::from(window.text_system().layout_line(text, size, &[run], None).width)
}

/// How wide `text` draws as a ruler label or count (for the app's layout).
pub fn ruler_text_width(text: &str, window: &Window) -> f32 {
    text_width(text, RULER_TEXT, window)
}

/// One mark on the ruler: the actions (or exported cues) on one frame, or a cluster of frames too close to tell apart.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RulerMark {
    /// Its centre, in the ruler's own coordinates.
    pub x: f32,
    /// A cluster's span (0 for one frame): drawn as a bracket from `x - span / 2` to `x + span / 2`.
    pub span: f32,
    /// Only exported cues here: drawn hollow.
    pub hollow: bool,
    /// The selected action is here.
    pub selected: bool,
    /// An action here has a problem.
    pub problem: bool,
    /// The count badge under the axis ("3", or "…" for a cluster), when there is room for it.
    pub badge: Option<SharedString>,
    /// Filtered out of the list: drawn faint.
    pub faint: bool,
}

/// Everything the ruler draws, in its own coordinates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RulerScene {
    /// The width this scene was laid out for; the ruler reports its real width when it differs.
    pub width: f32,
    /// Frame labels: their centre and text.
    pub labels: Vec<(f32, SharedString)>,
    /// What the ruler says instead of frames ("The anim isn't loaded…").
    pub note: Option<SharedString>,
    /// The frame grid: the x of frame 0 and how wide a frame is (0: no grid).
    pub origin_px: f32,
    pub frame_px: f32,
    pub frames: u32,
    pub marks: Vec<RulerMark>,
    pub playhead: Option<f32>,
    /// Where a dragged action started (a thin mark), and where it would land with its label ("25  +2").
    pub origin: Option<f32>,
    pub live: Option<(f32, SharedString)>,
    pub focus_ring: bool,
}

type PointerHandler = Rc<dyn Fn(LanesPointer, &mut Window, &mut App) -> bool>;
type KeyHandler = Rc<dyn Fn(&LaneKey, &mut Window, &mut App) -> bool>;
type WidthHandler = Rc<dyn Fn(f32, &mut Window, &mut App)>;
type MenuSource = Rc<dyn Fn(f32, f32, &mut Window, &mut App) -> Vec<MenuEntry>>;

fn hsla(c: Oklch, alpha: f32) -> Hsla {
    c.with_alpha(alpha).hsla()
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w.max(0.)), px(h.max(0.))))
}

struct Painter<'a> {
    origin: gpui_kit::Point<Pixels>,
    p: &'a Palette,
}

impl Painter<'_> {
    fn at(&self, b: Bounds<Pixels>) -> Bounds<Pixels> {
        Bounds::new(self.origin + b.origin, b.size)
    }

    fn fill(&self, b: Bounds<Pixels>, color: Hsla, radius: f32, window: &mut Window) {
        window.paint_quad(fill(self.at(b), color).corner_radii(px(radius)));
    }

    #[allow(clippy::too_many_arguments, reason = "a frame's place, fill, edge and corners")]
    fn frame(&self, b: Bounds<Pixels>, background: Hsla, edge: Hsla, width: f32, radius: f32, window: &mut Window) {
        window.paint_quad(quad(self.at(b), px(radius), background, px(width), edge, gpui_kit::BorderStyle::default()));
    }

    /// `s` centred on `cx` (or left at `x` when `centre` is false), its top at `y`.
    #[allow(clippy::too_many_arguments, reason = "a text run's place, style and colour")]
    fn text(&self, s: &SharedString, x: f32, y: f32, centre: bool, style: Text, color: Hsla, window: &mut Window, cx: &mut App) -> f32 {
        let (size, line) = (px(style.size_px()), px(style.line_px()));
        let font = gpui_kit::font(style.family());
        let run = TextRun { len: s.len(), font, color, background_color: None, underline: None, strikethrough: None };
        let shaped = window.text_system().shape_line(s.clone(), size, &[run], None);
        let w = f32::from(shaped.width);
        let left = if centre { (x - w / 2.).round() } else { x };
        shaped.paint(self.origin + point(px(left), px(y)), line, TextAlign::Left, None, window, cx).ok();
        w
    }
}

fn paint_ruler(s: &RulerScene, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let p = Theme::get(cx).palette;
    let pt = Painter { origin: bounds.origin, p: &p };
    let w = f32::from(bounds.size.width);
    let line = RULER_TEXT.line_px();
    if s.focus_ring {
        pt.frame(rect(1., 1., w - 2., RULER_HEIGHT - 2.), hsla(p.card, 0.), p.accent.hsla(), 2., 4., window);
    }
    // The axis: a recessed band across the clip, frames on it as hairlines where they are wide enough to tell apart.
    let (left, right) = (RULER_PAD, (w - RULER_PAD).max(RULER_PAD + 1.));
    pt.frame(rect(left - 1., AXIS_TOP, right - left + 2., AXIS_HEIGHT), p.sunken.hsla(), p.border.hsla(), 1., 3., window);
    if s.frame_px >= 4. && s.frames > 0 {
        let faint = hsla(p.border, 0.55);
        for f in 1..s.frames {
            let x = (s.origin_px + f as f32 * s.frame_px).round();
            pt.fill(rect(x, AXIS_TOP + 1., 1., AXIS_HEIGHT - 2.), faint, 0., window);
        }
    }
    if let Some(note) = &s.note {
        pt.text(note, left, (AXIS_TOP - line) / 2. + 1., false, RULER_TEXT, p.subtle.hsla(), window, cx);
    }
    for (x, label) in &s.labels {
        pt.text(label, *x, 2., true, RULER_TEXT, p.subtle.hsla(), window, cx);
        pt.fill(rect(x.round(), AXIS_TOP - 3., 1., 3.), p.border_strong.hsla(), 0., window);
    }
    if let Some(x) = s.origin {
        // Where the dragged action came from: a thin, dotted mark through the axis.
        let mut y = AXIS_TOP - 2.;
        while y < AXIS_TOP + AXIS_HEIGHT + 2. {
            pt.fill(rect(x.round(), y, 1., 2.), p.muted.hsla(), 0., window);
            y += 4.;
        }
    }
    for m in &s.marks {
        paint_mark(&pt, m, window, cx);
    }
    if let Some(x) = s.playhead {
        let x = x.round();
        let accent = p.accent.hsla();
        pt.fill(rect(x, AXIS_TOP - 4., 1., AXIS_HEIGHT + 8.), accent, 0., window);
        let o = pt.origin;
        let mut flag = gpui_kit::PathBuilder::fill();
        flag.move_to(o + point(px(x - 4.), px(AXIS_TOP - 9.)));
        flag.line_to(o + point(px(x + 5.), px(AXIS_TOP - 9.)));
        flag.line_to(o + point(px(x + 0.5), px(AXIS_TOP - 3.)));
        flag.close();
        if let Ok(path) = flag.build() {
            window.paint_path(path, accent);
        }
    }
    if let Some((x, label)) = &s.live {
        let x = x.round();
        pt.fill(rect(x - 1., AXIS_TOP - 2., 3., AXIS_HEIGHT + 4.), p.accent.hsla(), 1., window);
        let tw = text_width(label, RULER_TEXT, window) + 10.;
        let l = (x - tw / 2.).clamp(1., (w - tw - 1.).max(1.));
        pt.fill(rect(l, 1., tw, line + 2.), p.accent.hsla(), 3., window);
        pt.text(label, l + 5., 2., false, RULER_TEXT, p.on_accent.hsla(), window, cx);
    }
}

fn paint_mark(pt: &Painter<'_>, m: &RulerMark, window: &mut Window, cx: &mut App) {
    let p = pt.p;
    let a = if m.faint { 0.4 } else { 1. };
    let colour = if m.selected {
        p.accent
    } else if m.problem {
        p.danger
    } else {
        p.fg
    };
    let (top, h) = (AXIS_TOP - 1., AXIS_HEIGHT + 2.);
    if m.span > 0. {
        // A cluster: a bracket over its frames, which never reads as one frame.
        let (l, r) = ((m.x - m.span / 2.).round(), (m.x + m.span / 2.).round());
        pt.fill(rect(l, top, 1., h), hsla(colour, a), 0., window);
        pt.fill(rect(r, top, 1., h), hsla(colour, a), 0., window);
        pt.fill(rect(l, top + h - 2., r - l + 1., 2.), hsla(colour, a), 0., window);
    } else if m.hollow {
        pt.frame(rect(m.x.round() - 2., top + 2., 5., h - 4.), hsla(p.card, 0.), hsla(if m.selected { p.accent } else { p.muted }, a), 1., 1., window);
    } else {
        pt.frame(rect(m.x.round() - 2., top, 5., h), hsla(colour, a), hsla(p.sunken, a), 1., 1., window);
    }
    if let Some(badge) = &m.badge {
        let tw = text_width(badge, RULER_TEXT, window).max(7.) + 8.;
        let b = rect((m.x - tw / 2.).round(), COUNT_TOP, tw, COUNT_HEIGHT);
        let (bg, edge, fg) = if m.selected { (p.accent, p.accent, p.on_accent) } else { (p.card, p.border_strong, p.fg) };
        pt.frame(b, hsla(bg, a), hsla(edge, a), 1., 3., window);
        pt.text(badge, m.x, COUNT_TOP + (COUNT_HEIGHT - RULER_TEXT.line_px()) / 2., true, RULER_TEXT, hsla(fg, a), window, cx);
    }
}

/// Plumbing both controls share: the pointer in their own coordinates, from the press until the release wherever the
/// pointer goes.
fn pointer_events(origin: &Entity<Cell<gpui_kit::Point<Pixels>>>, bounds: Bounds<Pixels>, handler: &PointerHandler, window: &mut Window, cx: &mut App) {
    origin.read(cx).set(bounds.origin);
    let moved = handler.clone();
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let local = e.position - bounds.origin;
        moved(
            LanesPointer::Move {
                x: f32::from(local.x),
                y: f32::from(local.y),
                shift: e.modifiers.shift,
                alt: e.modifiers.alt,
                inside: bounds.contains(&e.position),
                pressed: e.pressed_button == Some(MouseButton::Left),
            },
            window,
            cx,
        );
    });
    let up = handler.clone();
    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || e.button != MouseButton::Left {
            return;
        }
        let local = e.position - bounds.origin;
        up(LanesPointer::Up { x: f32::from(local.x), y: f32::from(local.y) }, window, cx);
    });
}

/// The keyed state holding where a control was last painted (window coordinates).
fn origin_state(id: &ElementId, suffix: &str, window: &mut Window, cx: &mut App) -> Entity<Cell<gpui_kit::Point<Pixels>>> {
    let key = SharedString::from(format!("{id:?}-{suffix}"));
    window.use_keyed_state(ElementId::from(key), cx, |_, _| Cell::new(point(px(0.), px(0.))))
}

/// The notetracks editor's overview: the whole clip on one ruler, a tick on every occupied frame (hollow for cues
/// exported in the xanim), a count where several actions share a frame, the playhead, and while an action is dragged
/// its origin and where it would land.
///
/// # Use when
/// Apex's notetracks editor (app-specific).
/// # Don't use when
/// Anything else: a plain range with marks is `SliderMarks`.
/// # Example
/// ```ignore
/// NoteRuler::new("note-lanes", "Notetracks timeline", help, scene, &focus).on_pointer(…).on_key(…).on_width(…)
/// ```
#[derive(IntoElement)]
pub struct NoteRuler {
    id: ElementId,
    label: SharedString,
    help: SharedString,
    scene: RulerScene,
    focus: FocusHandle,
    on_pointer: Option<PointerHandler>,
    on_key: Option<KeyHandler>,
    on_width: Option<WidthHandler>,
    menu: Option<MenuSource>,
}

impl NoteRuler {
    /// `help` is the accessible value (what is selected, where the playhead is).
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, help: impl Into<SharedString>, scene: RulerScene, focus: &FocusHandle) -> Self {
        NoteRuler { id: id.into(), label: label.into(), help: help.into(), scene, focus: focus.clone(), on_pointer: None, on_key: None, on_width: None, menu: None }
    }

    /// The pointer, in the ruler's coordinates. Return true from a left press to open the ruler's menu there (a
    /// cluster of frames lists them).
    pub fn on_pointer(mut self, handler: impl Fn(LanesPointer, &mut Window, &mut App) -> bool + 'static) -> Self {
        self.on_pointer = Some(Rc::new(handler));
        self
    }

    /// Keys while focused; return true for a key used (it goes no further).
    pub fn on_key(mut self, handler: impl Fn(&LaneKey, &mut Window, &mut App) -> bool + 'static) -> Self {
        self.on_key = Some(Rc::new(handler));
        self
    }

    /// The ruler was laid out at a width other than the scene's: lay it out again for it.
    pub fn on_width(mut self, handler: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_width = Some(Rc::new(handler));
        self
    }

    /// The menu for a point (a right press, or a left press the pointer handler asked a menu for).
    pub fn menu(mut self, source: impl Fn(f32, f32, &mut Window, &mut App) -> Vec<MenuEntry> + 'static) -> Self {
        self.menu = Some(Rc::new(source));
        self
    }
}

impl RenderOnce for NoteRuler {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        // Use the kit's existing timeline surface for focus, pointer capture, keyboard,
        // accessible value, width reporting and context menus. Only its painting changes.
        let base = LanesScene { width: self.scene.width, height: RULER_HEIGHT, ..Default::default() };
        let mut input = NoteLanes::new(self.id, self.label, self.help, base, &self.focus);
        if let Some(handler) = self.on_pointer {
            input = input.on_pointer(move |event, window, cx| {
                if handler(event, window, cx) {
                    titanium::menu::right_click_at(window.mouse_position(), window, cx);
                }
            });
        }
        if let Some(handler) = self.on_key {
            input = input.on_key(move |key, window, cx| handler(key, window, cx));
        }
        if let Some(handler) = self.on_width {
            input = input.on_width(move |width, window, cx| handler(width, window, cx));
        }
        if let Some(menu) = self.menu {
            input = input.menu(move |x, y, window, cx| menu(x, y, window, cx));
        }
        let painter = canvas(|_, _, _| (), move |bounds, _, window, cx| paint_ruler(&self.scene, bounds, window, cx))
            .absolute()
            .top_0()
            .left_0()
            .size_full();
        div().relative().w_full().flex_none().h(px(RULER_HEIGHT)).cursor_crosshair().child(input).child(painter)
    }
}

// ── The frame cells ──────────────────────────────────────────────────────────────────────────────────────────────

/// One frame cell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameCell {
    pub frame: i32,
    /// The selected action is (or, while dragged, would be) here; or with nothing selected, the playhead.
    pub current: bool,
    /// Where a dragged action started.
    pub origin: bool,
    /// Other actions on this frame: a dot under the number.
    pub others: bool,
    /// The playhead is here (an underline), when it isn't the current cell.
    pub playhead: bool,
    /// Past the clip or before the first legal frame: drawn faint, and not a target.
    pub off: bool,
}

/// The frame cells' scene: the cells left to right, each `pitch` wide.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CellsScene {
    pub width: f32,
    pub pitch: f32,
    pub cells: Vec<FrameCell>,
    /// Retiming (accent) rather than stepping the pose (plain).
    pub moving: bool,
    pub focus_ring: bool,
}

fn paint_cells(s: &CellsScene, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let p = Theme::get(cx).palette;
    let pt = Painter { origin: bounds.origin, p: &p };
    let total = s.pitch * s.cells.len() as f32;
    pt.frame(rect(0., 0., total, CELLS_HEIGHT), p.sunken.hsla(), if s.focus_ring { p.accent.hsla() } else { p.border.hsla() }, 1., 3., window);
    let line = CELL_TEXT.line_px();
    for (i, c) in s.cells.iter().enumerate() {
        let x = (i as f32 * s.pitch).round();
        let w = ((i + 1) as f32 * s.pitch).round() - x;
        if i > 0 {
            pt.fill(rect(x, 1., 1., CELLS_HEIGHT - 2.), p.border.hsla(), 0., window);
        }
        if c.current {
            let edge = if s.moving { p.accent } else { p.border_strong };
            pt.frame(rect(x + 1., 1., w - 1., CELLS_HEIGHT - 2.), hsla(p.accent, if s.moving { 0.18 } else { 0.1 }), edge.hsla(), 1., 2., window);
        }
        if c.origin {
            pt.fill(rect(x + w / 2. - 0.5, 2., 1., 5.), p.muted.hsla(), 0., window);
        }
        let fg = if c.off {
            hsla(p.subtle, 0.6)
        } else if c.current && s.moving {
            p.accent.hsla()
        } else {
            p.fg.hsla()
        };
        let label = SharedString::from(c.frame.to_string());
        pt.text(&label, x + w / 2., (CELLS_HEIGHT - line) / 2. - 1., true, CELL_TEXT, fg, window, cx);
        if c.others {
            pt.fill(rect(x + w / 2. - 2., CELLS_HEIGHT - 7., 4., 4.), hsla(p.muted, if c.off { 0.5 } else { 1. }), 2., window);
        }
        if c.playhead && !c.current {
            pt.fill(rect(x + 4., CELLS_HEIGHT - 3., w - 8., 2.), p.accent.hsla(), 1., window);
        }
    }
}

/// A single line of frame cells: press or drag across them to pick a frame (the app moves the selected action, or
/// the pose when nothing is selected). The cells keep still under the pointer for the whole drag.
///
/// # Use when
/// Apex's notetracks editor (app-specific).
#[derive(IntoElement)]
pub struct FrameCells {
    id: ElementId,
    label: SharedString,
    help: SharedString,
    scene: CellsScene,
    focus: Option<FocusHandle>,
    on_pointer: Option<PointerHandler>,
    on_width: Option<WidthHandler>,
}

impl FrameCells {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, help: impl Into<SharedString>, scene: CellsScene) -> Self {
        FrameCells { id: id.into(), label: label.into(), help: help.into(), scene, focus: None, on_pointer: None, on_width: None }
    }

    /// The handle a press focuses (the editor's own, so its keys keep working).
    pub fn focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// The pointer, in the cells' coordinates (`x / pitch` is the cell).
    pub fn on_pointer(mut self, handler: impl Fn(LanesPointer, &mut Window, &mut App) -> bool + 'static) -> Self {
        self.on_pointer = Some(Rc::new(handler));
        self
    }

    /// The cells were laid out at a width other than the scene's.
    pub fn on_width(mut self, handler: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_width = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for FrameCells {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let origin = origin_state(&self.id, "origin", window, cx);
        let scene = Rc::new(self.scene);
        let (paint_scene, pointer, width_handler, paint_origin) = (scene.clone(), self.on_pointer.clone(), self.on_width.clone(), origin.clone());
        let painter = canvas(
            move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
                let w = f32::from(bounds.size.width);
                if let Some(h) = &width_handler
                    && (w - paint_scene.width).abs() > 0.5
                {
                    let h = h.clone();
                    window.on_next_frame(move |window, cx| h(w, window, cx));
                }
                bounds
            },
            move |bounds: Bounds<Pixels>, _: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                paint_cells(&scene, bounds, window, cx);
                match &pointer {
                    Some(handler) => pointer_events(&paint_origin, bounds, handler, window, cx),
                    None => paint_origin.read(cx).set(bounds.origin),
                }
            },
        )
        .absolute()
        .size_full();
        let mut el = div()
            .id(self.id)
            .role(Role::Slider)
            .aria_label(self.label)
            .aria_value(self.help)
            .test_support()
            .relative()
            .w_full()
            .flex_none()
            .h(px(CELLS_HEIGHT))
            .cursor_pointer()
            .child(painter);
        if let Some(handler) = self.on_pointer {
            let focus = self.focus;
            el = el.on_mouse_down(MouseButton::Left, move |e, window, cx| {
                if let Some(f) = &focus {
                    f.focus(window, cx);
                }
                let local = e.position - origin.read(cx).get();
                handler(
                    LanesPointer::Down { x: f32::from(local.x), y: f32::from(local.y), clicks: e.click_count, shift: e.modifiers.shift, alt: e.modifiers.alt },
                    window,
                    cx,
                );
            });
        }
        el
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenes_compare_by_value() {
        let a = RulerScene { width: 300., marks: vec![RulerMark { x: 20., badge: Some("3".into()), ..Default::default() }], ..Default::default() };
        assert_eq!(a.clone(), a);
        let c = CellsScene { width: 300., pitch: 40., cells: vec![FrameCell { frame: 23, current: true, ..Default::default() }], ..Default::default() };
        assert_eq!(c.clone(), c);
    }

    // Keep the counts under the axis and inside the ruler at every build.
    const _: () = {
        assert!(AXIS_TOP + AXIS_HEIGHT < COUNT_TOP);
        assert!(COUNT_TOP + COUNT_HEIGHT <= RULER_HEIGHT);
    };
}
