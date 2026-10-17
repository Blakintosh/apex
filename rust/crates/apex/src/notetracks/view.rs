//! Drawing the dock and the lanes' input (C# `NotetrackDockView`, `NotetrackLanes`, AP-NOTE-08..30): the transport
//! row, the lanes as a scene of pills, and the table's rows.

use titanium::actions::Focusable as _;
use titanium::notes::{DockBody, LaneBand, ScrollBand, LaneKey, LanePill, LanesPointer, LanesScene, NoteLanes, NoteRowFrame, lane_text_width};
use titanium::prelude::*;

use super::layout::{self, BOTTOM, LABEL_WIDTH, PILL_HEIGHT, RULER_HEIGHT, TOP};
use super::model::{self, Lane};
use super::{Dock, Press};
use crate::commands::act;
use crate::editor::widgets::Widget;

/// The table's empty text (AP-NOTE-08).
const EMPTY: &str = "No notes yet. + Add note (Insert) puts one at the playhead; double-click a lane to put one at its frame.";
const NO_CLIP: &str = "The anim isn't loaded: notes edit in the table below";
const EXPORTED: &str = "Exported in the xanim file: it has no GDT entry to edit";

impl Dock {
    fn measure(&mut self, s: &str, window: &Window) -> f32 {
        if let Some(w) = self.widths.get(s) {
            return *w;
        }
        let w = lane_text_width(s, window);
        if self.widths.len() > 1024 {
            self.widths.clear();
        }
        self.widths.insert(s.to_owned(), w);
        w
    }

    fn current_layout(&mut self, window: &Window) -> layout::Layout {
        if let Some(l) = &self.layout
            && (l.width - self.width).abs() < 0.5
            && l.last_frame == self.last_frame
        {
            return l.clone();
        }
        let texts: Vec<String> = self
            .lane_markers
            .iter()
            .flat_map(|m| [layout::label(m, false), layout::label(m, true)])
            .collect();
        for t in &texts {
            self.measure(t, window);
        }
        let widths = &self.widths;
        let measure = |s: &str| widths.get(s).copied().unwrap_or(s.chars().count() as f32 * 6.);
        let l = layout::layout(&self.lanes, &self.lane_markers, self.last_frame, self.width, &measure);
        self.layout = Some(l.clone());
        l
    }

    fn scene(&mut self, window: &Window) -> LanesScene {
        let l = self.current_layout(window);
        let (width, last) = (self.width, self.last_frame);
        // The ruler's labels, measured.
        let mut probe: Vec<String> = Vec::new();
        if last > 0 {
            probe.push(last.to_string());
            let mut f = 0;
            while f < last {
                probe.push(f.to_string());
                f += 1.max(last / 200);
            }
        }
        for t in &probe {
            self.measure(t, window);
        }
        let measure = |s: &str| self.widths.get(s).copied().unwrap_or(s.chars().count() as f32 * 6.);
        let ruler = layout::ruler(last, width, &measure).into_iter().map(|(x, t)| (x, SharedString::from(t))).collect();
        let focused = self.focus.is_focused(window);
        let ring = self.focus_visible && focused;
        let dragging = self.press.as_ref().filter(|p| p.drag.is_some()).map(|p| p.key.clone());
        let mut pills: Vec<LanePill> = l
            .pills
            .iter()
            .map(|p| {
                let m = &self.lane_markers[p.marker];
                let faded = dragging.as_deref() == Some(m.key.as_str());
                LanePill {
                    key: m.key.clone().into(),
                    x: p.x,
                    y: p.y,
                    w: p.w,
                    h: PILL_HEIGHT,
                    text: p.show_text.then(|| p.label.clone().into()),
                    read_only: m.read_only,
                    selected: self.selected.as_deref() == Some(m.key.as_str()),
                    hover: self.hover.as_deref() == Some(m.key.as_str()) && !faded,
                    problem: m.problem,
                    silent: m.silent,
                    past_end: p.past_end,
                    faded,
                }
            })
            .collect();
        let mut drop = None;
        let mut parked = None;
        if let Some(press) = &self.press
            && let Some(f) = press.drag
            && let Some(original) = pills.iter().find(|p| p.key.as_ref() == press.key).cloned()
        {
            let x = layout::x_of(f64::from(f), last, width).round();
            pills.push(LanePill { x, selected: true, faded: false, past_end: false, hover: false, ..original });
            let label = match &press.snapped {
                Some(to) => format!("{f} · {to}"),
                None => f.to_string(),
            };
            drop = Some((x, label.into()));
            if (press.parked - f64::from(f)).abs() > 0.5 {
                parked = Some(layout::x_of(press.parked, last, width));
            }
        }
        let tip = self
            .hover
            .as_ref()
            .filter(|_| self.tip_shown)
            .and_then(|k| l.pills.iter().find(|p| self.lane_markers[p.marker].key == *k).map(|p| (p, k)))
            .map(|(p, _)| (p.x, p.y, SharedString::from(self.lane_markers[p.marker].tip.clone())));
        LanesScene {
            width,
            height: l.height,
            track_left: LABEL_WIDTH,
            track_width: layout::track_width(width),
            ruler_top: TOP,
            ruler_height: RULER_HEIGHT,
            bottom: BOTTOM,
            ruler,
            ruler_note: (last <= 0).then(|| NO_CLIP.into()),
            lanes: self
                .lanes
                .iter()
                .enumerate()
                .map(|(i, lane)| LaneBand {
                    name: lane.name().into(),
                    top: l.lane_tops[i],
                    height: l.lane_height(i),
                    current: ring && i == self.key_lane,
                    faint: *lane == Lane::FromAnim,
                })
                .collect(),
            pills,
            playhead: (last > 0).then(|| layout::x_of(self.frame, last, width)),
            parked,
            drop,
            focus_ring: ring,
            tip,
        }
    }

    // ── Lanes input ──────────────────────────────────────────────────────────────────────────────────────────────

    #[allow(clippy::too_many_lines, reason = "one match over the lanes' pointer events, as C#'s three handlers")]
    fn pointer(&mut self, e: LanesPointer, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = self.layout.clone() else { return };
        let (last, width) = (self.last_frame, self.width);
        match e {
            LanesPointer::Down { x, y, clicks, .. } => {
                self.focus_visible = false;
                self.close_tip();
                let hit = l.hit(x, y).map(|p| self.lane_markers[p.marker].clone());
                if clicks == 2 {
                    if let Some(m) = &hit {
                        self.edit(&m.key.clone(), window, cx);
                        return;
                    }
                    if let Some(i) = l.lane_at(y)
                        && self.lanes[i] != Lane::FromAnim
                        && x >= LABEL_WIDTH
                    {
                        let frame = layout::frame_at(x, last, width).round() as i32;
                        self.add(self.lanes[i], frame, window, cx);
                        return;
                    }
                }
                if let Some(m) = hit {
                    if let Some(i) = self.lanes.iter().position(|ln| *ln == m.lane) {
                        self.key_lane = i;
                    }
                    self.press = Some(Press {
                        key: m.key.clone(),
                        frame: m.frame,
                        can_retime: m.can_retime,
                        x,
                        last_x: x,
                        drag_x: x,
                        parked: self.frame,
                        drag: None,
                        snapped: None,
                    });
                    self.select(Some(m.key), false, true, cx);
                    return;
                }
                if last <= 0 {
                    return;
                }
                if let Some(i) = l.lane_at(y) {
                    self.key_lane = i;
                }
                self.scrubbing = true;
                let f = layout::frame_at(x, last, width).round();
                self.with_pane(cx, |p, cx| {
                    p.begin_scrub(cx);
                    p.scrub_to(f, cx);
                });
                cx.notify();
            }
            LanesPointer::Move { x, y, shift, alt, inside, pressed } => {
                if self.scrubbing {
                    if pressed {
                        let f = layout::frame_at(x, last, width).round();
                        self.with_pane(cx, |p, cx| p.scrub_to(f, cx));
                    }
                    return;
                }
                if let Some(mut press) = self.press.clone() {
                    if !pressed || !press.can_retime || last <= 0 || (press.drag.is_none() && !layout::past_slop(press.x, x)) {
                        return;
                    }
                    if press.drag.is_none() {
                        // The preview follows the drag: its sounds play as a scrub.
                        self.with_pane(cx, |p, cx| p.begin_scrub(cx));
                    }
                    // Shift moves the marker a quarter as fast as the pointer; it keeps the spot it was grabbed by.
                    let step = layout::drag_step(press.x, press.frame, press.drag_x, press.last_x, x, shift, alt, press.parked, &self.lane_markers, last, width);
                    press.last_x = x;
                    press.drag_x = step.drag_x;
                    let (frame, snapped) = (step.frame, step.snapped);
                    let moved = press.drag != Some(frame) || press.snapped != snapped;
                    press.drag = Some(frame);
                    press.snapped = snapped;
                    self.press = Some(press);
                    if moved {
                        self.with_pane(cx, |p, cx| p.scrub_to(f64::from(frame), cx));
                        cx.notify();
                    }
                    return;
                }
                let hit = if inside { l.hit(x, y).map(|p| self.lane_markers[p.marker].key.clone()) } else { None };
                self.set_hover(hit, cx);
            }
            LanesPointer::Up { .. } => {
                let press = self.press.take();
                let dragged = press.as_ref().is_some_and(|p| p.drag.is_some());
                if self.scrubbing || dragged {
                    self.scrubbing = false;
                    self.with_pane(cx, |p, cx| p.end_scrub(cx));
                }
                match press {
                    Some(p) if p.drag.is_none() => self.select(Some(p.key), true, true, cx),
                    Some(p) if p.drag != Some(p.frame) => {
                        let to = p.drag.unwrap_or(p.frame);
                        self.retime(&p.key, to, false, window, cx);
                    }
                    _ => {}
                }
                cx.notify();
            }
            LanesPointer::Context { x, y } => {
                if let Some(p) = l.hit(x, y) {
                    let key = self.lane_markers[p.marker].key.clone();
                    self.select(Some(key), false, true, cx);
                }
            }
        }
    }

    /// Esc during a drag: the marker stays and the playhead goes back to where it was parked.
    fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        let Some(press) = self.press.take() else { return };
        let parked = press.parked;
        self.with_pane(cx, |p, cx| {
            p.scrub_to(parked, cx);
            p.end_scrub(cx);
        });
        cx.notify();
    }

    /// The lanes' keys (AP-NOTE-28); ← → Space Home End reach the preview's own commands through the key scope.
    fn key(&mut self, k: &LaneKey, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let selected = self.selected.clone().filter(|s| self.rows.get(s).is_some());
        let plain = !k.ctrl && !k.shift && !k.alt;
        let editable = selected.as_ref().is_some_and(|s| self.rows.get(s).is_some_and(|r| !r.is_read_only()));
        let retime = selected.as_ref().is_some_and(|s| self.fields.get(s).is_some_and(|f| f.can_retime));
        let dragging = self.press.as_ref().is_some_and(|p| p.drag.is_some());
        let handled = match k.key.as_ref() {
            "escape" if plain && dragging => {
                self.cancel_drag(cx);
                true
            }
            "escape" if plain && selected.is_some() => {
                self.select(None, false, false, cx);
                true
            }
            "delete" | "backspace" if plain && editable => {
                if let Some(s) = &selected {
                    self.remove(s, window, cx);
                }
                true
            }
            "enter" if plain && selected.is_some() => {
                if let Some(s) = &selected {
                    self.edit(s, window, cx);
                }
                true
            }
            "insert" if plain => {
                let lane = self.lanes.get(self.key_lane).copied().unwrap_or(Lane::Notes);
                self.add_on_lane(lane, window, cx);
                true
            }
            "up" | "down" if plain && !self.lanes.is_empty() => {
                let down = k.key.as_ref() == "down";
                self.key_lane = if down { (self.key_lane + 1).min(self.lanes.len() - 1) } else { self.key_lane.saturating_sub(1) };
                let lane = self.lanes[self.key_lane];
                let nearest = layout::nearest_in_lane(&self.lane_markers, lane, self.frame, self.last_frame).map(|i| self.lane_markers[i].key.clone());
                self.select(nearest, false, true, cx);
                true
            }
            "left" | "right" if k.ctrl && !k.shift && !k.alt => {
                self.neighbour(if k.key.as_ref() == "right" { 1 } else { -1 }, cx);
                true
            }
            "left" | "right" if k.shift && !k.ctrl && !k.alt && retime => {
                self.nudge(if k.key.as_ref() == "right" { 1 } else { -1 }, window, cx);
                true
            }
            _ => false,
        };
        // Driven from the keyboard (even after a click focused it): show where the keys go.
        self.focus_visible = true;
        cx.notify();
        handled
    }

    // ── Drawing ──────────────────────────────────────────────────────────────────────────────────────────────────

    fn transport(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let (count, tip) = self.rows.count();
        let mut row = hstack().gap(Space::S1).pad_x(Space::S2).align(Align::Center).min_height(ControlSize::Large);
        if self.has_clip {
            let (b, p, f) = (this.clone(), this.clone(), this.clone());
            row = row
                .child(IconButton::new("dock-step-back", Icon::StepBack, "Previous frame (← or ,)").on_click(move |_, _, cx| {
                    b.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.step(-1, cx)));
                }))
                .child(IconButton::new("dock-play", if self.playing { Icon::Pause } else { Icon::Play }, "Play or pause animation").on_click(move |_, _, cx| {
                    p.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.toggle_play(cx)));
                }))
                .child(IconButton::new("dock-step-forward", Icon::StepForward, "Next frame (→ or .)").on_click(move |_, _, cx| {
                    f.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.step(1, cx)));
                }))
                .child(text(Text::MonoSmall, self.label.clone()).fg(Fg::Muted))
                .child(divider());
        }
        // The row's blank stretch folds the dock on a double-click, as the handle does (AP-ANIM-11).
        let editor = self.editor.clone();
        row = row
            .child(
                hstack()
                    .gap(Space::S1_5)
                    .align(Align::Center)
                    .child(text(Text::BodyStrong, "Notetracks").tooltip(tip.clone()))
                    .child(text(Text::Body, count).fg(Fg::Subtle).truncate().tooltip(tip)),
            )
            .child(titanium::preview_parts::ActiveSpacer::new("dock-transport-space").on_double_click(move |_, cx| {
                editor.update(cx, |e, cx| e.toggle_dock_folded(cx)).ok();
            }));
        if self.has_clip {
            let lp = this.clone();
            row = row.child(
                Checkbox::new("dock-loop", "Loop", self.looping)
                    .on_toggle(move |on, _, cx| lp.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.set_loop(on, cx)))),
            );
        }
        let add = this;
        let mut button = Button::new("add-note", "+ Add note")
            .kind(ButtonKind::Ghost)
            .size(ControlSize::Compact)
            .tooltip(model::add_tip(self.frame))
            .on_click(move |_, window, cx| add.update(cx, |d, cx| d.add_at_playhead(window, cx)));
        if !self.can_add {
            button = button.disabled("All 50 notes are used");
        }
        row.child(button).into_any_element()
    }

    fn lanes_element(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let scene = self.scene(window);
        let selected_tip = self.selected.as_ref().and_then(|k| self.rows.get(k)).map(super::model::NoteRow::tip);
        let help = layout::announce(self.rows.len(), self.frame, self.last_frame, selected_tip.as_deref());
        let (p, k, w, m) = (cx.entity(), cx.entity(), cx.entity(), cx.entity());
        let natural = self.layout.as_ref().map_or(0., |l| l.height);
        let (band, _) = layout::split(self.body_height, natural);
        let lanes = NoteLanes::new("note-lanes", "Notetracks timeline", help, scene, &self.focus)
            .on_pointer(move |e, window, cx| p.update(cx, |d, cx| d.pointer(e, window, cx)))
            .on_key(move |key, window, cx| k.update(cx, |d, cx| d.key(key, window, cx)))
            .on_width(move |width, _, cx| {
                w.update(cx, |d, cx| {
                    if (d.width - width).abs() > 0.5 {
                        d.width = width;
                        d.layout = None;
                        cx.notify();
                    }
                })
            })
            .menu(move |x, y, _, cx| {
                m.update(cx, |d, cx| {
                    let key = d.layout.as_ref().and_then(|l| l.hit(x, y)).map(|p| d.lane_markers[p.marker].key.clone());
                    key.map(|k| d.menu_for(&k, cx)).unwrap_or_default()
                })
            });
        // The lanes scroll in their own band when the table's whole rows leave them less than their height.
        ScrollBand::new("note-lanes-band", band).child(lanes).into_any_element()
    }

    /// Table row `i` (AP-NOTE-08..13).
    fn row_element(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.order.get(i).and_then(|k| self.rows.get(k)).cloned() else { return hstack().into_any_element() };
        let Some(editor) = self.editor.upgrade() else { return hstack().into_any_element() };
        let f = self.fields.get(&row.key).cloned().unwrap_or_default();
        let e = editor.read(cx);
        let field = |p: Option<usize>| -> Option<AnyElement> {
            Some(match e.widgets.get(&p?)? {
                Widget::Number(w) => w.clone().into_any_element(),
                Widget::Choice(w, _) => w.clone().into_any_element(),
                Widget::Ref(w) => w.clone().into_any_element(),
                Widget::Color(w) => w.clone().into_any_element(),
                Widget::Lines(w, _) => w.clone().into_any_element(),
                Widget::Text(w) => TextField::new(w).mono().into_any_element(),
                Widget::File(w) => w.clone().into_any_element(),
                Widget::Suggest(w) => w.clone().into_any_element(),
                Widget::Slots(w) => w.clone().into_any_element(),
                Widget::Toggle(_) => return None,
            })
        };
        let frame_cell = match (f.frame.is_some() && f.linked.is_none()).then(|| field(f.frame)).flatten() {
            Some(el) => el,
            None => {
                let t = text(Text::Mono, row.frame_text(f.linked.is_some())).fg(Fg::Muted);
                match &f.linked {
                    Some(l) => t.tooltip(format!("On the frame of the exported note {l}. Right-click to use its own frame.")).into_any_element(),
                    None => t.into_any_element(),
                }
            }
        };
        let (action_cell, params_cell) = if row.is_read_only() {
            (
                text(Text::Mono, row.export_action()).fg(Fg::Muted).truncate().tooltip(EXPORTED).into_any_element(),
                text(Text::Mono, row.export_param()).fg(Fg::Muted).truncate().tooltip(EXPORTED).into_any_element(),
            )
        } else {
            let mut action = hstack().grow().gap(Space::S0_5).align(Align::Center);
            if let Some(p) = self.pickers.get(&row.key) {
                action = action.child(hstack().grow().child(p.clone()));
            }
            let mut undo = hstack().width(Width::IconSlot);
            if let (false, Some(was), Some(a)) = (f.added, f.action_was.clone(), f.action) {
                let ed = editor.downgrade();
                undo = undo.child(IconButton::new(("note-undo", i), Icon::Undo, format!("Undo this change (was {was})")).on_click(move |_, window, cx| {
                    ed.update(cx, |e, cx| e.undo_row(a, window, cx)).ok();
                }));
            }
            action = action.child(undo);
            let mut params = hstack().grow().gap(Space::S2).align(Align::Center);
            if f.show_param1
                && let Some(el) = field(f.param1)
            {
                params = params.child(hstack().grow().child(el));
            }
            if f.show_param2
                && let Some(el) = field(f.param2)
            {
                params = params.child(hstack().width(Width::FieldShort).child(el));
            }
            (action.into_any_element(), params.into_any_element())
        };
        let problem = row.problem.clone();
        let warn = hstack().width(Width::Column24).children(problem.clone().map(|p| Glyph::new(Icon::Warning, Some(Intent::Danger), p)));
        let (press, menu_open) = (cx.entity(), cx.entity());
        let key = row.key.clone();
        let key2 = row.key.clone();
        NoteRowFrame::new(("note-row", i), row.name())
            .selected(self.selected.as_deref() == Some(row.key.as_str()))
            .tooltip(problem)
            .on_press(move |_, cx| {
                press.update(cx, |d, cx| {
                    if d.selected.as_deref() != Some(key.as_str()) {
                        d.select(Some(key.clone()), false, false, cx);
                    }
                })
            })
            .menu(self.menu_for(&row.key, cx), move |window, cx| {
                // After the press is done: a field's own menu opening in the same press must not see the dock redraw.
                let (dock, key) = (menu_open.clone(), key2.clone());
                window.defer(cx, move |_, cx| {
                    dock.update(cx, |d, cx| {
                        if d.selected.as_deref() != Some(key.as_str()) {
                            d.select(Some(key), false, false, cx);
                        }
                    })
                });
            })
            .child(hstack().width(Width::Column96).child(frame_cell))
            .child(hstack().width(Width::Column64).child(text(Text::Body, row.track_text()).fg(Fg::Muted)))
            .child(hstack().width(Width::Column180).child(action_cell))
            .child(params_cell)
            .child(warn)
            .into_any_element()
    }

    fn table(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let head = |t: &'static str| text(Text::Micro, t).fg(Fg::Subtle);
        let header = hstack()
            .gap(Space::S3)
            .pad_x(Space::S3)
            .pad_y(Space::S1_5)
            .align(Align::Center)
            .child(hstack().width(Width::Column96).child(head("Frame")))
            .child(hstack().width(Width::Column64).child(head("Track")))
            .child(hstack().width(Width::Column180).child(head("Action")))
            .child(hstack().grow().child(head("Parameters")))
            .child(hstack().width(Width::Column24));
        let this = cx.entity();
        let list = FlowList::new("note-table", "Notes", &self.list, move |i, _, cx| this.update(cx, |d, cx| d.row_element(i, cx))).empty(EMPTY);
        vstack().grow().child(header).child(vstack().grow().child(list)).into_any_element()
    }

    /// Insert anywhere in the dock outside a field adds a note at the playhead (AP-NOTE-22).
    fn dock_key(&mut self, key: &str, plain: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if key != "insert" || !plain {
            return false;
        }
        let typing = self.editor.upgrade().is_some_and(|e| e.read(cx).focused_prop(window, cx).is_some())
            || self.pickers.values().any(|p| p.read(cx).focus_handle(cx).is_focused(window));
        if typing {
            return false;
        }
        self.add_at_playhead(window, cx);
        true
    }
}

impl Render for Dock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pane.is_none() {
            self.ensure_pane(cx);
        }
        // A field reached by Tab selects its row, without moving the playhead (AP-NOTE-14).
        let focused_prop = self.editor.upgrade().and_then(|e| e.read(cx).focused_prop(window, cx));
        let focused_row = self
            .fields
            .iter()
            .find(|(_, f)| focused_prop.is_some_and(|p| [f.frame, f.param1, f.param2].contains(&Some(p))))
            .map(|(k, _)| k.clone())
            .or_else(|| self.pickers.iter().find(|(_, p)| p.read(cx).focus_handle(cx).is_focused(window)).map(|(k, _)| k.clone()));
        if let Some(k) = focused_row
            && self.selected.as_ref() != Some(&k)
        {
            self.selected = Some(k);
        }
        let folded = crate::persist::settings::snapshot(cx).docks_collapsed.iter().any(|t| t.eq_ignore_ascii_case(super::DOCK_KEY));
        let transport = self.transport(cx);
        let this = cx.entity();
        let (a, b, c, d, e, k) = (this.clone(), this.clone(), this.clone(), this.clone(), this.clone(), this);
        let me = cx.entity();
        let mut body = DockBody::new("note-dock-body")
            .on_height(move |h, _, cx| {
                me.update(cx, |d, cx| {
                    if (d.body_height - h).abs() > 0.5 {
                        d.body_height = h;
                        cx.notify();
                    }
                })
            })
            .child(transport);
        if !folded {
            body = body.child(divider()).child(self.lanes_element(window, cx)).child(divider()).child(self.table(cx));
        }
        key_scope("AnimPreview", &self.focus_root)
            .on_action(move |_: &act::PlayPause, _, cx| a.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.toggle_play(cx))))
            .on_action(move |_: &act::PreviousFrame, _, cx| b.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.step(-1, cx))))
            .on_action(move |_: &act::NextFrame, _, cx| c.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.step(1, cx))))
            .on_action(move |_: &act::FirstFrame, _, cx| d.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.go_to(false, cx))))
            .on_action(move |_: &act::LastFrame, _, cx| e.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.go_to(true, cx))))
            .on_key_down(move |ev, window, cx| {
                let m = &ev.keystroke.modifiers;
                let plain = !m.control && !m.shift && !m.alt && !m.platform;
                let key = ev.keystroke.key.clone();
                if k.update(cx, |d, cx| d.dock_key(&key, plain, window, cx)) {
                    cx.stop_propagation();
                }
            })
            .child(body)
    }
}
