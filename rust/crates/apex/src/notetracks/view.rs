//! Drawing the notetracks editor and its input (AP-NOTE-08..30): the transport, the full-clip ruler, the frame cells
//! under it, the filter bar, and the chronological list whose active row is its inline editor.

use titanium::actions::Focusable as _;
use ap_timing::{CellsScene, FrameCell, FrameCells, NoteRuler, RulerMark, RulerScene, ruler_text_width};
use titanium::notes::{LanesPointer, NoteRowFrame, NoteTableHeader};
use titanium::prelude::*;

use super::layout::{self, Column};
use super::model::{self, Lane, NoteRow};
use super::{Dock, DockAction, Drag, RulerPress, Via};
use crate::commands::act;
use crate::editor::widgets::Widget;

/// The list's empty text (AP-NOTE-08).
const EMPTY: &str = "Choose + Add note or press Insert to add a note at the playhead. Double-click the ruler to add one at a specific frame.";
const FILTERED: &str = "Nothing matches the filter.";
const NO_CLIP: &str = "The anim isn't loaded: its actions still edit in the list";
const EXPORTED: &str = "Exported in the xanim file: add a linked action to retime or change it";
const LIST_HEADER: f32 = 26.;

/// The frame cells' window as last drawn: the pointer reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct CellsWindow {
    pub first: i32,
    pub n: usize,
    pub pitch: f32,
    pub lo: i32,
    pub hi: i32,
    pub moving: bool,
}

impl Dock {
    fn measure(&mut self, s: &str, window: &Window) -> f32 {
        if let Some(w) = self.widths.get(s) {
            return *w;
        }
        let w = ruler_text_width(s, window);
        if self.widths.len() > 1024 {
            self.widths.clear();
        }
        self.widths.insert(s.to_owned(), w);
        w
    }

    fn editor_width(&self) -> f32 {
        self.width.get().max(layout::MIN_WIDTH)
    }

    // ── The ruler ────────────────────────────────────────────────────────────────────────────────────────────────

    fn ruler_scene(&mut self, window: &Window) -> RulerScene {
        let (w, last) = (self.ruler_width, self.last_frame);
        let ticks: Vec<layout::Tick> = self
            .rows
            .iter()
            .map(|r| layout::Tick {
                key: r.key.clone(),
                frame: r.marker.frame,
                editable: !r.is_read_only(),
                selected: self.selected.as_deref() == Some(r.key.as_str()),
                problem: r.problem.is_some(),
                shown: self.shown.contains(&r.key),
            })
            .collect();
        self.marks = if last > 0 { layout::marks(&ticks, last, w) } else { Vec::new() };
        let mut probe = vec![last.to_string()];
        let mut f = 0;
        while last > 0 && f < last {
            probe.push(f.to_string());
            f += 1.max(last / 100);
        }
        for t in &probe {
            self.measure(t, window);
        }
        let measure = |s: &str| self.widths.get(s).copied().unwrap_or(s.chars().count() as f32 * 6.);
        let labels = layout::ruler_labels(last, w, &measure).into_iter().map(|(x, t)| (x, SharedString::from(t))).collect();
        let marks = self
            .marks
            .iter()
            .map(|m| RulerMark { x: m.x, span: m.span, hollow: m.hollow, selected: m.selected, problem: m.problem, badge: m.badge.clone().map(Into::into), faint: m.faint })
            .collect();
        let (origin, live) = match &self.drag {
            Some(d) if last > 0 => (
                (d.to != d.from).then(|| layout::x_of(f64::from(d.from), last, w)),
                Some((layout::x_of(f64::from(d.to), last, w), SharedString::from(layout::live_label(d.from, d.to)))),
            ),
            _ => (None, None),
        };
        RulerScene {
            width: w,
            labels,
            note: (last <= 0).then(|| NO_CLIP.into()),
            origin_px: layout::x_of(0., last, w),
            frame_px: layout::frame_px(last, w),
            frames: last.max(0).unsigned_abs(),
            marks,
            playhead: (last > 0).then(|| layout::x_of(self.frame, last, w)),
            origin,
            live,
            focus_ring: self.focus_visible,
        }
    }

    /// The pointer on the ruler; true asks for its menu (a cluster lists its frames).
    fn ruler_pointer(&mut self, e: LanesPointer, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (last, w) = (self.last_frame, self.ruler_width);
        if last <= 0 {
            return false;
        }
        match e {
            LanesPointer::Down { x, clicks, .. } => {
                self.focus_visible = false;
                if let Some(i) = layout::hit(&self.marks, x) {
                    let m = self.marks[i].clone();
                    let own = self.selected.as_ref().is_some_and(|s| m.keys.contains(s));
                    if clicks == 2 {
                        if let Some(s) = self.selected.clone().filter(|_| own) {
                            self.edit(&s, window, cx);
                        }
                        return false;
                    }
                    if m.is_cluster() {
                        return true;
                    }
                    if !own {
                        self.select(layout::pick_in_mark(&m, None), true, true, cx);
                    }
                    self.press = Some(RulerPress::Mark { mark: i, x, own });
                    return false;
                }
                let frame = layout::frame_at(x, last, w).round();
                if clicks == 2 {
                    self.add(Lane::Notes, (frame as i32).max(1), window, cx);
                    return false;
                }
                self.press = Some(RulerPress::Scrub);
                self.with_pane(cx, |p, cx| {
                    p.begin_scrub(cx);
                    p.scrub_to(frame, cx);
                });
            }
            LanesPointer::Move { x, shift, alt, pressed, .. } => match self.press.clone() {
                Some(RulerPress::Scrub) if pressed => {
                    let f = layout::frame_at(x, last, w).round();
                    self.with_pane(cx, |p, cx| p.scrub_to(f, cx));
                }
                Some(RulerPress::Mark { x: px, own: true, .. }) if pressed => {
                    let Some(key) = self.retimable() else { return false };
                    if self.drag.is_none() {
                        if !layout::past_slop(px, x) {
                            return false;
                        }
                        let from = self.rows.get(&key).map_or(1, |r| r.marker.frame);
                        self.begin_drag(key, from, Via::Ruler { last_x: px, travel: 0. }, cx);
                    }
                    let Some(Drag { from, pose, via: Via::Ruler { last_x, travel }, .. }) = self.drag.clone() else { return false };
                    let travel = travel + (x - last_x) * if shift { layout::FINE_FACTOR } else { 1. };
                    if let Some(d) = &mut self.drag {
                        d.via = Via::Ruler { last_x: x, travel };
                    }
                    let cues: Vec<i32> = self.rows.iter().filter(|r| r.is_read_only()).map(|r| r.marker.frame).collect();
                    let (to, _) = layout::drag_frame(from, travel, alt, pose, &cues, last, w);
                    self.drag_to(to, cx);
                }
                _ => {}
            },
            LanesPointer::Up { .. } => match self.press.take() {
                Some(RulerPress::Scrub) => self.with_pane(cx, |p, cx| p.end_scrub(cx)),
                Some(RulerPress::Mark { mark, own: true, .. }) => {
                    if self.drag.as_ref().is_some_and(|d| matches!(d.via, Via::Ruler { .. })) {
                        self.finish_drag(window, cx);
                    } else if let Some(m) = self.marks.get(mark).cloned() {
                        // A second click on the stack walks it.
                        self.select(layout::pick_in_mark(&m, self.selected.as_deref()), true, true, cx);
                    }
                }
                _ => {}
            },
            LanesPointer::Context { .. } => {}
        }
        cx.notify();
        false
    }

    /// The ruler's menu at `x`: a cluster lists its frames and names; a mark offers its selection's menu; the track
    /// adds an action there.
    fn ruler_menu(&mut self, x: f32, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let this = cx.entity().downgrade();
        let run = move |f: DockAction| {
            let this = this.clone();
            move |window: &mut Window, cx: &mut App| {
                let f = f.clone();
                this.update(cx, |d, cx| f(d, window, cx)).ok();
            }
        };
        match layout::hit(&self.marks, x).and_then(|i| self.marks.get(i).cloned()) {
            Some(m) if m.is_cluster() => m
                .keys
                .iter()
                .filter_map(|k| self.rows.get(k))
                .map(|r| {
                    let k = r.key.clone();
                    let source = if r.is_read_only() { "  (from anim)" } else { "" };
                    MenuEntry::item(format!("F{}  {}{source}", r.marker.frame, r.name()), run(std::rc::Rc::new(move |d, _, cx| d.select(Some(k.clone()), true, true, cx))))
                })
                .collect(),
            Some(m) => {
                let key = self.selected.clone().filter(|s| m.keys.contains(s)).or_else(|| layout::pick_in_mark(&m, None));
                key.map(|k| self.menu_for(&k, cx)).unwrap_or_default()
            }
            None => {
                let frame = (layout::frame_at(x, self.last_frame, self.ruler_width).round() as i32).max(1);
                vec![
                    MenuEntry::item(format!("Add action at frame {frame}"), run(std::rc::Rc::new(move |d, w, cx| d.add(Lane::Notes, frame, w, cx))))
                        .disabled(self.add_blocked.clone()),
                ]
            }
        }
    }

    // ── The frame cells ──────────────────────────────────────────────────────────────────────────────────────────

    fn cells_window(&self, timing: f32) -> CellsWindow {
        let moving = self.retimable().is_some();
        let committed = |k: &str| self.rows.get(k).map(|r| r.marker.frame);
        let playhead = self.frame.round() as i32;
        let anchor = match &self.drag {
            Some(d) => d.from,
            None => self.cells_scrub.or_else(|| self.selected.as_deref().and_then(committed)).unwrap_or(playhead),
        };
        let n = layout::cell_count(timing);
        let lo = i32::from(moving);
        let hi = if self.last_frame > 0 { self.last_frame.max(anchor) } else { anchor.max(lo) + n as i32 };
        let first = layout::cell_window(anchor, n, lo, hi);
        let pitch = layout::cell_pitch(timing - layout::CELL_RESERVED, n);
        CellsWindow { first, n, pitch, lo, hi, moving }
    }

    fn cells_scene(&self, win: CellsWindow) -> CellsScene {
        let playhead = self.frame.round() as i32;
        let sel = self.selected.clone();
        let current = match &self.drag {
            Some(d) => Some(d.to),
            None if win.moving => sel.as_deref().and_then(|k| self.rows.get(k)).map(|r| r.marker.frame),
            None => Some(playhead),
        };
        let cells = (0..win.n)
            .map(|i| {
                let f = win.first + i as i32;
                FrameCell {
                    frame: f,
                    current: current == Some(f),
                    origin: self.drag.as_ref().is_some_and(|d| d.from == f && d.to != f),
                    others: self.rows.iter().any(|r| !r.is_read_only() && r.marker.frame == f && sel.as_deref() != Some(r.key.as_str())),
                    playhead: self.has_clip && playhead == f,
                    off: f < win.lo || (self.last_frame > 0 && f > self.last_frame),
                }
            })
            .collect();
        CellsScene { width: win.pitch * win.n as f32, pitch: win.pitch, cells, moving: win.moving, focus_ring: false }
    }

    fn cell_frame(&self, x: f32) -> Option<i32> {
        let win = self.cells;
        let f = win.first + layout::cell_at(x, win.pitch, win.n) as i32;
        (f >= win.lo && (self.last_frame <= 0 || f <= self.last_frame)).then_some(f)
    }

    fn cells_pointer(&mut self, e: LanesPointer, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match e {
            LanesPointer::Down { x, .. } => {
                let Some(f) = self.cell_frame(x) else { return false };
                if let Some(key) = self.retimable() {
                    self.begin_drag(key, f, Via::Cells, cx);
                } else if self.last_frame > 0 {
                    self.cells_scrub = Some(self.cells.first + (self.cells.n / 2) as i32);
                    self.with_pane(cx, |p, cx| {
                        p.begin_scrub(cx);
                        p.scrub_to(f64::from(f), cx);
                    });
                }
            }
            LanesPointer::Move { x, pressed: true, .. } => {
                let x = x.clamp(0., (self.cells.pitch * self.cells.n as f32 - 1.).max(0.));
                let Some(f) = self.cell_frame(x) else { return false };
                if self.drag.as_ref().is_some_and(|d| d.via == Via::Cells) {
                    self.drag_to(f, cx);
                } else if self.cells_scrub.is_some() {
                    self.with_pane(cx, |p, cx| p.scrub_to(f64::from(f), cx));
                }
            }
            LanesPointer::Up { .. } => {
                if self.drag.as_ref().is_some_and(|d| d.via == Via::Cells) {
                    self.finish_drag(window, cx);
                } else if self.cells_scrub.take().is_some() {
                    self.with_pane(cx, |p, cx| p.end_scrub(cx));
                    cx.notify();
                }
            }
            _ => {}
        }
        false
    }

    // ── Keys ─────────────────────────────────────────────────────────────────────────────────────────────────────

    /// The editor's keys outside text entry: Escape, Delete, Enter, Insert, ↑ ↓ (rows), Ctrl+← → (adjacent events),
    /// Shift+← → (nudge), Ctrl+Shift+D (duplicate at playhead). ← → Space Home End are the preview's own commands
    /// through the key scope.
    fn dock_key(&mut self, k: &titanium::notes::LaneKey, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if k.key.as_ref() == "escape" && self.cancel_drag(cx) {
            return true;
        }
        if self.typing(window, cx) {
            return false;
        }
        let selected = self.selected.clone().filter(|s| self.rows.get(s).is_some());
        let plain = !k.ctrl && !k.shift && !k.alt;
        let editable = selected.as_ref().is_some_and(|s| self.rows.get(s).is_some_and(|r| !r.is_read_only()));
        let handled = match k.key.as_ref() {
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
                self.add_at_playhead(window, cx);
                true
            }
            "up" | "down" if plain => {
                self.walk(if k.key.as_ref() == "down" { 1 } else { -1 }, cx);
                true
            }
            "left" | "right" if k.ctrl && !k.shift && !k.alt => {
                self.neighbour(if k.key.as_ref() == "right" { 1 } else { -1 }, cx);
                true
            }
            "left" | "right" if k.shift && !k.ctrl && !k.alt && self.retimable().is_some() => {
                self.nudge(if k.key.as_ref() == "right" { 1 } else { -1 }, window, cx);
                true
            }
            "d" if k.ctrl && k.shift && !k.alt && editable => {
                if let Some(s) = &selected {
                    self.duplicate(s, window, cx);
                }
                true
            }
            _ => false,
        };
        if handled {
            self.focus_visible = true;
            cx.notify();
        }
        handled
    }

    // ── Drawing ──────────────────────────────────────────────────────────────────────────────────────────────────

    /// The transport (AP-NOTE-08, AP-PREV-27 to -30): step back, play (the row's one filled control), step forward,
    /// the readout, then Loop and the frame entry where there is room, Play around and the overflow.
    fn transport(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let no_clip = (!self.has_clip).then_some(NO_CLIP)
            .or_else(|| (!crate::preview::anim_is_visible(self.record, cx)).then_some("Show this animation in the preview first"));
        let (b, p, f) = (this.clone(), this.clone(), this.clone());
        let mut back = IconButton::new("dock-step-back", Icon::StepBack, "Previous frame (← or ,)").on_click(move |_, _, cx| {
            b.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.step(-1, cx)));
        });
        let mut play = IconButton::new("dock-play", if self.playing { Icon::Pause } else { Icon::Play }, "Play or pause animation")
            .kind(ButtonKind::Primary)
            .tooltip(if self.playing { "Pause (Space)" } else { "Play (Space)" })
            .on_click(move |_, _, cx| {
                p.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.toggle_play(cx)));
            });
        let mut forward = IconButton::new("dock-step-forward", Icon::StepForward, "Next frame (→ or .)").on_click(move |_, _, cx| {
            f.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.step(1, cx)));
        });
        if let Some(why) = no_clip {
            (back, play, forward) = (back.disabled(why), play.disabled(why), forward.disabled(why));
        }
        let readout = panel(Surface::Sunken)
            .border(Border::Default)
            .radius(Radius::Sm)
            .pad_x(Space::S2)
            .min_height(ControlSize::Compact)
            .justify(Justify::Center)
            .child(text(Text::MonoSmall, model::readout(self.frame, self.last_frame)).fg(Fg::Default).tooltip(model::readout_tip(self.last_frame, &self.label)));
        let steps = self.editor_width() >= 470.;
        let mut row = hstack().gap(Space::S1).align(Align::Center)
            .children(steps.then_some(back)).child(play).children(steps.then_some(forward))
            .child(hstack().pad_x(Space::S1).child(readout));
        if !compact {
            let lp = this.clone();
            let mut looping = Checkbox::new("dock-loop", "Loop", self.looping).on_toggle(move |on, _, cx| lp.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.set_loop(on, cx))));
            if let Some(why) = no_clip {
                looping = looping.disabled(why);
            }
            row = row.child(looping);
            if let Some(goto) = &self.goto {
                row = row.child(vstack().width(Width::Column72).child(TextField::new(goto).mono()));
            }
        }
        let pa = this.clone();
        let target = self.selected.as_ref().and_then(|s| self.rows.get(s)).map(|r| r.marker.frame);
        let mut around = Button::new("play-around", "Play around")
            .size(ControlSize::Compact)
            .tooltip(match target {
                Some(f) => format!("Play a moment either side of frame {f}, then pause back on it"),
                None => "Play a moment either side of the playhead, then pause back on it".to_owned(),
            })
            .on_click(move |_, _, cx| pa.update(cx, |d, cx| d.play_around(cx)));
        if let Some(why) = no_clip {
            around = around.disabled(why);
        }
        let overflow = MenuButton::new("note-more", "More actions", self.overflow_entries(compact, cx)).icon(Icon::More);
        hstack()
            .gap(Space::S2)
            .pad_x(Space::S2)
            .align(Align::Center)
            .min_height(ControlSize::Large)
            .child(row)
            .child(spacer())
            .child(around)
            .child(overflow)
            .into_any_element()
    }

    /// The overflow menu: what a narrow editor folds away, and the rarer adds.
    fn overflow_entries(&self, compact: bool, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let this = cx.entity().downgrade();
        let run = move |f: DockAction| {
            let this = this.clone();
            move |window: &mut Window, cx: &mut App| {
                let f = f.clone();
                this.update(cx, |d, cx| f(d, window, cx)).ok();
            }
        };
        let mut entries = Vec::new();
        if self.editor_width() < 470. {
            for (label, delta, key) in [("Previous frame", -1, "←"), ("Next frame", 1, "→")] {
                entries.push(MenuEntry::item(label, run(std::rc::Rc::new(move |d, _, cx| d.with_pane(cx, |p, cx| p.step(delta, cx))))).hint(key));
            }
        }
        if compact {
            let on = !self.looping;
            entries.push(MenuEntry::item("Loop", run(std::rc::Rc::new(move |d, _, cx| d.with_pane(cx, |p, cx| p.set_loop(on, cx))))).checked(self.looping));
            entries.push(MenuEntry::Separator);
        }
        if let Some(pane) = &self.pane && self.has_clip && crate::preview::anim_is_visible(self.record, cx) {
            entries.extend(crate::preview::notes::review_menu(pane, None, cx));
            entries.push(MenuEntry::Separator);
        }
        let retimable = self.retimable();
        entries.push(
            MenuEntry::item("Move to playhead", run(std::rc::Rc::new(|d, w, cx| d.move_to_playhead(w, cx))))
                .disabled(retimable.is_none().then_some("Select an action with its own frame")),
        );
        let sel = self.selected.clone().filter(|s| self.rows.get(s).is_some_and(|r| !r.is_read_only()));
        entries.push(
            MenuEntry::item(
                "Duplicate at playhead",
                run(std::rc::Rc::new(move |d, w, cx| {
                    if let Some(s) = sel.clone() {
                        d.duplicate(&s, w, cx);
                    }
                })),
            )
            .hint("Ctrl+Shift+D")
            .disabled(if self.selected.as_ref().is_none_or(|s| self.rows.get(s).is_none_or(NoteRow::is_read_only)) { Some("Select an action".to_owned()) } else { self.add_blocked.clone() }),
        );
        entries.push(MenuEntry::Separator);
        for ((label, lane), full) in [("Add FX action", Lane::Fx), ("Add sound action", Lane::Sound)].into_iter().zip(self.category_full) {
            entries.push(MenuEntry::item(label, run(std::rc::Rc::new(move |d, w, cx| d.add(lane, model::add_frame(d.frame), w, cx))))
                .detail("Use a dedicated slot at the playhead").disabled(full.then_some("All slots in this category are in use")));
        }
        entries.push(MenuEntry::item("Add start action", run(std::rc::Rc::new(|d, w, cx| d.add_boundary(true, w, cx))))
            .detail("Plays as the clip starts").disabled(self.boundary_full[0].then_some("All start slots are in use")));
        entries.push(MenuEntry::item("Add end action", run(std::rc::Rc::new(|d, w, cx| d.add_boundary(false, w, cx))))
            .detail("Plays as the clip ends").disabled(self.boundary_full[1].then_some("All end slots are in use")));
        entries
    }

    fn filter_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let counts = self.rows.counts();
        let this = cx.entity();
        let add = this.clone();
        let mut add_button = Button::new("add-note", "+ Add note")
            .kind(ButtonKind::Primary)
            .size(ControlSize::Compact)
            .tooltip(model::add_tip(self.frame))
            .on_click(move |_, window, cx| add.update(cx, |d, cx| d.add_at_playhead(window, cx)));
        if let Some(why) = &self.add_blocked {
            add_button = add_button.disabled(why.clone());
        }
        let (a, c, p) = (this.clone(), this.clone(), this);
        let cues_on = self.filter.cues_shown(counts);
        let width = self.editor_width();
        let compact = width < 700.;
        let cues = if compact { "Cues" } else { "From anim" };
        let mut row = hstack()
            .gap(Space::S1)
            .align(Align::Center)
            .child(add_button)
            .child(FilterChip::new("note-filter-actions", format!("Actions {}", counts.actions), Intent::Accent).active(self.filter.actions).faint(counts.actions == 0).on_toggle(
                move |_, cx| {
                    a.update(cx, |d, cx| {
                        d.filter.actions = !d.filter.actions;
                        d.refilter(cx);
                        cx.notify();
                    })
                },
            ))
            .child(FilterChip::new("note-filter-cues", format!("{cues} {}", counts.cues), Intent::Accent).active(cues_on).faint(counts.cues == 0).on_toggle(move |_, cx| {
                c.update(cx, |d, cx| {
                    d.filter.cues = Some(!cues_on);
                    d.refilter(cx);
                    cx.notify();
                })
            }))
            .children((!compact || counts.problems > 0 || self.filter.problems).then(|| {
                FilterChip::new("note-filter-problems", format!("Problems {}", counts.problems), if counts.problems > 0 { Intent::Danger } else { Intent::Accent })
                    .active(self.filter.problems)
                    .faint(counts.problems == 0)
                    .enabled(counts.problems > 0 || self.filter.problems)
                    .on_toggle(move |_, cx| {
                        p.update(cx, |d, cx| {
                            d.filter.problems = !d.filter.problems;
                            d.refilter(cx);
                            cx.notify();
                        })
                    })
            }));
        if !compact {
            row = row.child(spacer());
        }
        let mut bar = vstack().gap(Space::S1).pad_x(Space::S2).pad_y(Space::S1);
        // On small panes keep the search and reset controls together below the note actions.
        if width < 560. {
            bar = bar.child(row);
            row = hstack().gap(Space::S1).align(Align::Center);
        }
        if self.filter.is_narrowed() {
            // Every action and cue listed again, the box emptied.
            let all = cx.entity();
            row = row.child(
                Button::new("note-filter-clear", if compact { "All".to_owned() } else { format!("Show all {}", counts.actions + counts.cues) })
                    .size(ControlSize::Compact)
                    .tooltip("Clear the filter")
                    .on_click(move |_, _, cx| {
                        all.update(cx, |d, cx| {
                            d.filter = model::Filter { cues: Some(true), ..model::Filter::default() };
                            d.empty_query(cx);
                            d.refilter(cx);
                            cx.notify();
                        })
                    }),
            );
        }
        if let Some(q) = &self.query {
            let field = if compact { vstack().grow() } else {
                vstack().width(if width < 820. { Width::FieldShort } else { Width::FieldMedium })
            };
            row = row.child(field.child(SearchField::new(q)));
        }
        bar.child(row).into_any_element()
    }

    /// The line above the cells: what they move, and by how much.
    fn move_line(&self) -> AnyElement {
        let sel = self.selected.as_ref().and_then(|s| self.rows.get(s));
        let (title, name, detail) = match (sel, &self.drag) {
            (Some(r), Some(d)) => ("Move", r.name(), format!("{} \u{2192} {}  ({:+})", d.from, d.to, d.to - d.from)),
            (Some(r), None) if self.retimable().is_some() => ("Move", r.name(), format!("Frame {}", r.marker.frame)),
            (Some(r), None) if r.is_read_only() => ("Cue", r.name(), format!("Frame {}  \u{b7}  exported in the xanim", r.marker.frame)),
            (Some(r), None) => {
                let why = if self.fields.get(&r.key).is_some_and(|f| f.linked.is_some()) { "linked: detach to move it" } else { "on the clip's boundary" };
                ("Action", r.name(), format!("Frame {}  \u{b7}  {why}", r.marker.frame))
            }
            (None, _) => ("Pose", String::new(), "Select an action to move it  \u{b7}  Shift+\u{2190} \u{2192} nudges".to_owned()),
        };
        hstack()
            .gap(Space::S1_5)
            .align(Align::Center)
            .child(text(Text::BodyStrong, title))
            .child(hstack().grow().child(text(Text::MonoSmall, name).truncate()))
            .child(text(Text::Caption, detail).fg(Fg::Muted).truncate())
            .into_any_element()
    }

    fn timing(&mut self, timing: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let scene = self.ruler_scene(window);
        let tip = self.selected.as_ref().and_then(|k| self.rows.get(k)).map(NoteRow::tip);
        let help = layout::announce(self.rows.len(), self.frame, self.last_frame, tip.as_deref());
        let (p, w, m) = (cx.entity(), cx.entity(), cx.entity());
        let ruler = NoteRuler::new("note-lanes", "Notetracks timeline", help, scene, &self.focus)
            .on_pointer(move |e, window, cx| p.update(cx, |d, cx| d.ruler_pointer(e, window, cx)))
            .on_width(move |width, _, cx| {
                w.update(cx, |d, cx| {
                    if (d.ruler_width - width).abs() > 0.5 {
                        d.ruler_width = width;
                        cx.notify();
                    }
                })
            })
            .menu(move |x, _, _, cx| m.update(cx, |d, cx| d.ruler_menu(x, cx)));
        self.cells = self.cells_window(timing);
        self.cells_width = self.cells.pitch * self.cells.n as f32;
        let cells_help = match self.cells.moving {
            true => "Drag or click a frame to move the selected action",
            false => "Drag or click a frame to move the pose",
        };
        let c = cx.entity();
        let cells = FrameCells::new("note-cells", "Frames", cells_help, self.cells_scene(self.cells))
            .focus(&self.focus)
            .on_pointer(move |e, window, cx| c.update(cx, |d, cx| d.cells_pointer(e, window, cx)));
        let (l, r) = (cx.entity(), cx.entity());
        let moving = self.cells.moving;
        let tip = |dir: &str| if moving { format!("Move the action a frame {dir} (Shift+{})", if dir == "earlier" { "\u{2190}" } else { "\u{2192}" }) } else { format!("Step a frame {dir}") };
        let nudge_l = IconButton::new("note-nudge-back", Icon::ArrowLeft, tip("earlier")).on_click(move |_, window, cx| {
            l.update(cx, |d, cx| if d.retimable().is_some() { d.nudge(-1, window, cx) } else { d.with_pane(cx, |p, cx| p.step(-1, cx)) })
        });
        let nudge_r = IconButton::new("note-nudge-forward", Icon::ArrowRight, tip("later")).on_click(move |_, window, cx| {
            r.update(cx, |d, cx| if d.retimable().is_some() { d.nudge(1, window, cx) } else { d.with_pane(cx, |p, cx| p.step(1, cx)) })
        });
        vstack()
            .child(hstack().pad_x(Space::S1).child(ruler))
            .child(
                vstack()
                    .gap(Space::S1)
                    .pad_x(Space::S3)
                    .pad_y(Space::S1_5)
                    .children((f32::from(window.bounds().size.height) >= 520.).then(|| self.move_line()))
                    .child(hstack().gap(Space::S1).align(Align::Center).child(nudge_l).child(SizedPane::new(self.cells_width).child(cells)).child(nudge_r)),
            )
            .into_any_element()
    }

    // ── The list ─────────────────────────────────────────────────────────────────────────────────────────────────

    fn widget(&self, p: Option<usize>, cx: &App) -> Option<AnyElement> {
        let e = self.editor.upgrade()?;
        let e = e.read(cx);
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
    }

    /// A row's parameter as text: its first, then its second where shown.
    fn param_text(&self, row: &NoteRow, f: &super::RowFields, cx: &App) -> String {
        if row.is_read_only() {
            return row.export_param();
        }
        let value = |p: Option<usize>| -> String {
            self.editor.upgrade().and_then(|e| p.map(|i| e.read(cx).states[i].value.trim().to_owned())).unwrap_or_default()
        };
        let mut parts = Vec::new();
        if f.show_param1 {
            parts.push(value(f.param1));
        }
        if f.show_param2 {
            parts.push(value(f.param2));
        }
        if parts.is_empty() {
            parts.push(row.marker.param.clone().unwrap_or_default());
        }
        parts.retain(|p| !p.is_empty());
        parts.join("  \u{b7}  ")
    }

    /// List row `i`: a plain line, or the selected row's inline editor (AP-NOTE-08..13).
    fn row_element(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.shown.get(i).and_then(|k| self.rows.get(k)).cloned() else { return hstack().into_any_element() };
        let f = self.fields.get(&row.key).cloned().unwrap_or_default();
        let active = self.selected.as_deref() == Some(row.key.as_str());
        let columns = layout::list_columns(self.editor_width());
        let linked = f.linked.is_some();
        let drag_to = self.drag.as_ref().filter(|d| d.key == row.key).map(|d| d.to);
        let frame_text = match drag_to {
            Some(to) => format!("{} \u{2192} {to}", row.marker.frame),
            None => model::frame_cell_text(&row, linked, self.last_frame),
        };
        let frame_fg = if row.problem.is_some() && row.marker.frame > self.last_frame && self.last_frame > 0 { Fg::Default } else { Fg::Muted };
        let frame_cell = match (active && f.can_retime && drag_to.is_none()).then(|| self.widget(f.frame, cx)).flatten() {
            Some(el) => el,
            None => {
                let t = text(Text::Mono, frame_text).fg(if active { Fg::Default } else { frame_fg });
                match &f.linked {
                    Some(l) => t.tooltip(format!("Plays on the frame of the cue {l}. Detach to give it its own.")).into_any_element(),
                    None => t.into_any_element(),
                }
            }
        };
        let (action_cell, params_cell) = if row.is_read_only() {
            (
                text(Text::Body, row.export_action()).fg(Fg::Muted).truncate().tooltip(EXPORTED).into_any_element(),
                text(Text::Mono, row.export_param()).fg(Fg::Muted).truncate().tooltip(EXPORTED).into_any_element(),
            )
        } else if active {
            let action = match self.pickers.get(&row.key) {
                Some(p) => hstack().grow().child(p.clone()).into_any_element(),
                None => text(Text::Body, row.marker.action.clone().unwrap_or_default()).into_any_element(),
            };
            let bone2 = f.show_param2 && model::is_bone_param(&f.param2_name);
            let bone1 = !bone2 && f.show_param1 && model::is_bone_param(&f.param1_name);
            let mut params = hstack().grow().gap(Space::S1).align(Align::Center);
            if f.show_param1
                && !bone1
                && let Some(el) = self.widget(f.param1, cx)
            {
                params = params.child(vstack().grow().child(el));
            }
            if f.show_param2
                && !bone2
                && let Some(el) = self.widget(f.param2, cx)
            {
                params = params.child(vstack().grow().child(el));
            }
            (action, params.into_any_element())
        } else {
            (
                text(Text::Body, row.marker.action.clone().unwrap_or_default()).truncate().into_any_element(),
                text(Text::Mono, self.param_text(&row, &f, cx)).truncate().into_any_element(),
            )
        };
        let glyph = row.problem.clone().map(|p| Glyph::new(Icon::Warning, Some(Intent::Danger), p));
        let source = model::source_text(&row, linked);
        let mut slots = (Some(frame_cell), Some(action_cell), Some(params_cell), glyph);
        let cells: Vec<AnyElement> = columns
            .iter()
            .map(|c| {
                let cell = hstack().align(Align::Center);
                let cell = match c.column {
                    Column::Frame => cell.children(slots.0.take()),
                    Column::Action => cell.children(slots.1.take()),
                    Column::Params => cell.children(slots.2.take()),
                    Column::Source => cell.child(text(Text::Caption, source).fg(Fg::Subtle)),
                    Column::Problem => cell.children(slots.3.take()),
                };
                SizedPane::new(c.w).child(cell).into_any_element()
            })
            .collect();
        let (press, menu_open) = (cx.entity(), cx.entity());
        let (key, key2) = (row.key.clone(), row.key.clone());
        let line = NoteRowFrame::new(("note-row", i), row.name())
            .selected(active)
            .tooltip(row.problem.clone())
            .on_press(move |window, cx| {
                press.update(cx, |d, cx| {
                    // A row click selects and seeks; a press into its field still gets the press.
                    if d.selected.as_deref() != Some(key.as_str()) {
                        d.focus.focus(window, cx);
                        d.select(Some(key.clone()), true, false, cx);
                    }
                })
            })
            .menu(self.menu_for(&row.key, cx), move |window, cx| {
                // After the press is done: a field's own menu opening in the same press must not see the list redraw.
                let (dock, key) = (menu_open.clone(), key2.clone());
                window.defer(cx, move |_, cx| {
                    dock.update(cx, |d, cx| {
                        if d.selected.as_deref() != Some(key.as_str()) {
                            d.select(Some(key), false, false, cx);
                        }
                    })
                });
            })
            .children(cells);
        if !active {
            return line.into_any_element();
        }
        vstack().child(line).child(self.details(&row, &f, cx)).into_any_element()
    }

    /// The active row's second line: the fields only some actions have (a bone), the link, the sound that played,
    /// and the row's commands.
    fn details(&self, row: &NoteRow, f: &super::RowFields, cx: &mut Context<Self>) -> AnyElement {
        let compact = layout::compact(self.editor_width());
        let mut line = hstack().gap(if compact { Space::S1 } else { Space::S2 }).pad_x(Space::S3).pad_y(Space::S1).align(Align::Center);
        let this = cx.entity();
        if row.is_read_only() {
            line = line.child(text(Text::Caption, EXPORTED).fg(Fg::Muted).truncate()).child(spacer());
        } else {
            let bone2 = f.show_param2 && model::is_bone_param(&f.param2_name);
            let bone1 = !bone2 && f.show_param1 && model::is_bone_param(&f.param1_name);
            let bone = if bone2 { Some((f.param2, &f.param2_name)) } else if bone1 { Some((f.param1, &f.param1_name)) } else { None };
            if let Some((p, name)) = bone
                && let Some(el) = self.widget(p, cx)
            {
                let width = if compact { Width::Column96 } else { Width::FieldShort };
                line = line.child(text(Text::Caption, name.clone()).fg(Fg::Muted)).child(vstack().width(width).child(el));
            }
            if let Some(l) = &f.linked {
                line = line.child(Glyph::new(Icon::Link, None, "Linked")).child(text(Text::Caption, format!("Plays on cue {l}")).fg(Fg::Muted).truncate());
                let (d, key) = (this.clone(), row.key.clone());
                line = line.child(
                    Button::new("note-detach", if compact { "Detach" } else { "Detach at current frame" })
                        .size(ControlSize::Compact)
                        .tooltip("Give it its own frame where it plays now, in one step")
                        .on_click(move |_, window, cx| d.update(cx, |d, cx| d.detach(&key, window, cx))),
                );
            }
            if let (false, Some(was), Some(a)) = (f.added, f.action_was.clone(), f.action) {
                let ed = self.editor.clone();
                line = line.child(IconButton::new("note-undo", Icon::Undo, format!("Undo the action change (was {was})")).on_click(move |_, window, cx| {
                    ed.update(cx, |e, cx| e.undo_row(a, window, cx)).ok();
                }));
            }
            if !model::can_audition(row) {
                line = line.child(spacer());
            }
        }
        if model::can_audition(row) {
            let details = self.pane.as_ref().and_then(|p| p.read(cx).sound_details(&row.key)).unwrap_or_else(|| row.marker.describe());
            line = line.child(vstack().grow().child(text(Text::Caption, details.clone()).fg(Fg::Muted).truncate().tooltip(details.clone())));
            let (d, key) = (this.clone(), row.key.clone());
            let mut hear = IconButton::new("note-audition", Icon::Sound, "Audition this action alone").on_click(move |_, _, cx| d.update(cx, |d, cx| d.audition(&key, cx)));
            if !crate::preview::anim_is_visible(self.record, cx) {
                hear = hear.disabled("Show this animation in the preview first");
            } else if row.marker.sound_state != ap_audio::SoundState::Playable {
                hear = hear.disabled(details);
            }
            line = line.child(hear);
        }
        if row.is_read_only() {
            let (d, key) = (this.clone(), row.key.clone());
            let mut add = Button::new("note-add-linked", "Add linked action")
                .size(ControlSize::Compact)
                .tooltip("An action of the entry that plays on this cue's frame")
                .on_click(move |_, window, cx| d.update(cx, |d, cx| d.add_from_export(&key, window, cx)));
            if let Some(why) = &self.add_blocked {
                add = add.disabled(why.clone());
            }
            line = line.child(add);
        } else {
            if f.can_retime && !compact {
                let d = this.clone();
                let at = model::add_frame(self.frame);
                let mut mv = Button::new("note-move-playhead", "Move to playhead")
                    .size(ControlSize::Compact)
                    .tooltip(format!("Move it to frame {at}"))
                    .on_click(move |_, window, cx| d.update(cx, |d, cx| d.move_to_playhead(window, cx)));
                if row.marker.frame == at {
                    mv = mv.disabled("It's on the playhead's frame");
                }
                line = line.child(mv);
            }
            let (d, key) = (this.clone(), row.key.clone());
            let mut dup = IconButton::new("note-duplicate", Icon::Copy, "Duplicate at playhead (Ctrl+Shift+D)").on_click(move |_, window, cx| d.update(cx, |d, cx| d.duplicate(&key, window, cx)));
            if let Some(why) = &self.add_blocked {
                dup = dup.disabled(why.clone());
            }
            let (d, key) = (this.clone(), row.key.clone());
            let delete = Button::new("note-remove", "Delete note")
                .kind(ButtonKind::Ghost)
                .intent(Intent::Danger)
                .size(ControlSize::Compact)
                .tooltip("Delete this note (Del). Undo with Ctrl+Z.")
                .on_click(move |_, window, cx| d.update(cx, |d, cx| d.remove(&key, window, cx)));
            line = line.child(dup).child(delete);
        }
        line = line.child(IconButton::new("note-close", Icon::Close, "Close note editor (Esc)").on_click(move |_, window, cx| {
            this.update(cx, |d, cx| {
                // A focused field would otherwise reselect its row on the next render.
                d.focus.focus(window, cx);
                d.select(None, false, false, cx);
            })
        }));
        panel(Surface::Hover).child(line).into_any_element()
    }

    fn list(&mut self, short: bool, cx: &mut Context<Self>) -> AnyElement {
        let header = NoteTableHeader::new(LIST_HEADER).children(
            layout::list_columns(self.editor_width())
                .into_iter()
                .map(|c| SizedPane::new(c.w).child(hstack().align(Align::Center).child(text(Text::Micro, c.column.title()).fg(Fg::Subtle)))),
        );
        let this = cx.entity();
        let empty = if self.rows.is_empty() { EMPTY } else { FILTERED };
        let list = FlowList::new("note-table", "Notes", &self.list, move |i, _, cx| this.update(cx, |d, cx| d.row_element(i, cx))).empty(empty);
        vstack().grow().children((!short).then_some(header)).child(vstack().grow().child(list)).into_any_element()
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
            .or_else(|| self.pickers.iter().find(|(_, p)| p.read(cx).focus_handle(cx).contains_focused(window, cx)).map(|(k, _)| k.clone()));
        if let Some(k) = focused_row
            && self.selected.as_ref() != Some(&k)
        {
            self.select(Some(k), false, false, cx);
        }
        self.focus_visible &= self.focus.is_focused(window);
        let width = self.editor_width();
        let compact = layout::compact(width);
        let timing = layout::timing_width(width);
        let body = vstack().fill()
            .child(SizedPane::new(timing).child(self.transport(compact, cx)))
            .child(divider())
            .child(SizedPane::new(timing).child(self.timing(timing, window, cx)))
            .child(divider())
            .child(self.filter_bar(cx))
            .child(self.list(f32::from(window.bounds().size.height) < 520., cx));
        let this = cx.entity();
        let (a, b, c, d, e, k) = (this.clone(), this.clone(), this.clone(), this.clone(), this.clone(), this.clone());
        let me = this;
        key_scope("AnimPreview", &self.focus_root)
            .on_action(move |_: &act::PlayPause, _, cx| a.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.toggle_play(cx))))
            .on_action(move |_: &act::PreviousFrame, _, cx| b.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.step(-1, cx))))
            .on_action(move |_: &act::NextFrame, _, cx| c.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.step(1, cx))))
            .on_action(move |_: &act::FirstFrame, _, cx| d.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.go_to(false, cx))))
            .on_action(move |_: &act::LastFrame, _, cx| e.update(cx, |d, cx| d.with_pane(cx, |p, cx| p.go_to(true, cx))))
            .on_key_down(move |ev, window, cx| {
                let m = &ev.keystroke.modifiers;
                let key = titanium::notes::LaneKey { key: ev.keystroke.key.clone().into(), ctrl: m.control, shift: m.shift, alt: m.alt };
                if !m.platform && k.update(cx, |d, cx| d.dock_key(&key, window, cx)) {
                    cx.stop_propagation();
                }
            })
            .child(measured(&self.width, vstack()).fill().on_change(move |_, cx| me.update(cx, |_, cx| cx.notify())))
            .child(body)
    }
}
