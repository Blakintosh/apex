//! The xanim notetracks editor (C# `NotetrackDockViewModel`, `NotetrackDockView`, AP-NOTE; docs/rust/
//! animation-pane-proposal.md): a transport, a full-clip ruler that answers "where does this happen?", a single line of
//! frame cells that answers "is it two frames early?", and one chronological list of the entry's actions and the clip's
//! own cues. Selection is shared by all three and seeks the preview; a drag on the ruler or the cells is transient
//! until it is released, which writes one undo step. A note's fields are the editor's own widgets, so they validate
//! and undo like any field.
//!
//! Splits: `model` (pure rows, filters, counts, writes), `layout` (pure ruler, cells and list geometry), `view`
//! (drawing and input). A child of `editor` (by path), so it reads the
//! editor's rows directly.

pub(super) mod layout;
pub(super) mod model;
mod view;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use ap_audio::NotetrackMarker;
use ap_model::record::RecordId;
use titanium::actions::{FocusHandle, Focusable as _};
use titanium::note_picker::{NoteGroups, NotePicker, NotePickerEvent};
use titanium::prelude::*;

use super::{AssetEditor, EditorEvent};
use crate::editor::widgets::Widget;
use crate::preview::Pane;
use model::{Filter, Lane, NoteRow, Rows, Writes};

/// A menu item's work on the dock.
type DockAction = Rc<dyn Fn(&mut Dock, &mut Window, &mut Context<Dock>)>;

/// What a row edits through the editor: its properties (indices into the form) and what the rules say now.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct RowFields {
    pub frame: Option<usize>,
    pub action: Option<usize>,
    pub param1: Option<usize>,
    pub param2: Option<usize>,
    pub link: Option<usize>,
    pub linked: Option<String>,
    pub can_retime: bool,
    pub added: bool,
    pub show_param1: bool,
    pub show_param2: bool,
    pub param1_name: String,
    pub param2_name: String,
    /// The action before this session's change, for its ↶.
    pub action_was: Option<String>,
}

/// Where a retime is being dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Via {
    /// The selected mark on the ruler: where it was pressed, the last pointer x, and the travel so far (Shift slows it).
    Ruler { last_x: f32, travel: f32 },
    Cells,
}

/// A retime in progress: nothing is written until the release, and Escape puts the pose back.
#[derive(Clone, Debug, PartialEq)]
struct Drag {
    key: String,
    /// The committed frame, and where it would land now.
    from: i32,
    to: i32,
    /// The playhead before the drag.
    pose: f64,
    via: Via,
}

/// A press on the ruler.
#[derive(Clone, Debug, PartialEq)]
enum RulerPress {
    /// On a mark: `own` when the selection is already in it (a drag moves it; a click walks the stack).
    Mark { mark: usize, x: f32, own: bool },
    /// On the track: a scrub.
    Scrub,
}

pub struct Dock {
    editor: WeakEntity<AssetEditor>,
    record: RecordId,
    pane: Option<Entity<Pane>>,
    _pane_sub: Option<Subscription>,
    rows: Rows,
    fields: HashMap<String, RowFields>,
    pickers: HashMap<String, Entity<NotePicker>>,
    recent: Rc<RefCell<model::RecentActions>>,
    _picker_subs: Vec<Subscription>,
    selected: Option<String>,
    // ── The transport, as the preview says ──
    frame: f64,
    last_frame: i32,
    playing: bool,
    looping: bool,
    label: SharedString,
    has_clip: bool,
    /// The preview's markers when last synced: a change there syncs again.
    markers: Vec<NotetrackMarker>,
    /// The xanim's own cues (name, frame), for links.
    exports: Vec<(String, i32)>,
    // ── The list and its filter ──
    filter: Filter,
    query: Option<Entity<TextInput>>,
    goto: Option<Entity<TextInput>>,
    _input_subs: Vec<Subscription>,
    /// The keys listed, in order.
    shown: Vec<String>,
    list: FlowListState,
    /// Why nothing can be added, when the slots are full.
    add_blocked: Option<String>,
    boundary_full: [bool; 2],
    category_full: [bool; 2],
    // ── Timing ──
    /// The editor's measured width; the ruler's and the cells' as last drawn.
    width: Rc<Cell<f32>>,
    ruler_width: f32,
    cells_width: f32,
    cells: view::CellsWindow,
    marks: Vec<layout::Mark>,
    widths: HashMap<String, f32>,
    drag: Option<Drag>,
    press: Option<RulerPress>,
    /// The cells step the pose (nothing to move): their window stays put under the pointer.
    cells_scrub: Option<i32>,
    pub(super) focus: FocusHandle,
    pub(super) focus_root: FocusHandle,
    focus_visible: bool,
}

impl Dock {
    pub fn new(editor: WeakEntity<AssetEditor>, record: RecordId, cx: &mut Context<Self>) -> Dock {
        Dock {
            editor,
            record,
            pane: None,
            _pane_sub: None,
            rows: Rows::default(),
            fields: HashMap::new(),
            pickers: HashMap::new(),
            recent: Rc::default(),
            _picker_subs: Vec::new(),
            selected: None,
            frame: 0.,
            last_frame: 0,
            playing: false,
            looping: true,
            label: SharedString::default(),
            has_clip: false,
            markers: Vec::new(),
            exports: Vec::new(),
            filter: Filter::default(),
            query: None,
            goto: None,
            _input_subs: Vec::new(),
            shown: Vec::new(),
            list: FlowListState::new(0),
            add_blocked: None,
            boundary_full: [false; 2],
            category_full: [false; 2],
            width: Rc::new(Cell::new(680.)),
            ruler_width: 640.,
            cells_width: 0.,
            cells: view::CellsWindow::default(),
            marks: Vec::new(),
            widths: HashMap::new(),
            drag: None,
            press: None,
            cells_scrub: None,
            focus: cx.focus_handle().tab_index(0).tab_stop(true),
            focus_root: cx.focus_handle(),
            focus_visible: false,
        }
    }

    // ── Following the preview and the entry ──────────────────────────────────────────────────────────────────────

    /// Finds the anim's own preview (made when its tab first showed) and follows it.
    fn ensure_pane(&mut self, cx: &mut Context<Self>) {
        let now = crate::preview::notes::anim_pane(self.record, cx);
        if now.as_ref().map(Entity::entity_id) == self.pane.as_ref().map(Entity::entity_id) {
            return;
        }
        self._pane_sub = now.as_ref().map(|p| cx.observe(p, |d: &mut Dock, _, cx| d.pane_moved(cx)));
        self.pane = now;
    }

    /// The preview moved (a frame, play, a new clip, the markers): the transport and, if the markers changed, the rows.
    fn pane_moved(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = self.pane.clone() else { return };
        let (view, clip, markers_changed) = {
            let p = pane.read(cx);
            let markers = p.note_markers();
            (p.anim_view(), markers.is_some(), markers.is_some_and(|m| m != self.markers.as_slice()))
        };
        if let Some(v) = &view {
            self.frame = v.frame;
            self.playing = v.playing;
            self.looping = v.looping;
            self.label = v.label.clone();
        }
        let last = view.as_ref().map_or(0, |v| if clip { v.last_frame } else { 0 });
        if clip != self.has_clip || last != self.last_frame || markers_changed {
            // The rows follow the timeline; the editor's state is read when the window is at hand.
            let this = cx.entity();
            cx.defer(move |cx| {
                // The window it is in, even while another app has the focus.
                let Some(window) = cx.active_window().or_else(|| cx.windows().first().copied()) else { return };
                window.update(cx, |_, window, cx| this.update(cx, |d, cx| d.sync(window, cx))).ok();
            });
        }
        cx.notify();
    }

    /// Brings the rows, the ruler and the fields to the entry and the timeline (AP-NOTE-05): after an edit, a rule
    /// run, a clip loading.
    pub(super) fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_pane(cx);
        self.ensure_inputs(window, cx);
        let Some(editor) = self.editor.upgrade() else { return };
        let (view, clip) = match &self.pane {
            Some(p) => {
                let p = p.read(cx);
                (p.anim_view(), p.note_markers().map(|m| (m.to_vec(), p.export_notes().to_vec())))
            }
            None => (None, None),
        };
        self.has_clip = clip.is_some();
        if let Some(v) = &view {
            self.frame = v.frame;
            self.playing = v.playing;
            self.looping = v.looping;
            self.label = v.label.clone();
        }
        self.last_frame = if self.has_clip { view.as_ref().map_or(0, |v| v.last_frame) } else { 0 };
        // The entry's notes from its values now, not from the preview's markers, which follow the store later.
        let values: HashMap<String, String> = {
            let e = editor.read(cx);
            e.document.read(cx).store.effective_values(e.id).iter().map(|(k, v)| (k.to_owned(), v.clone())).collect()
        };
        let last_frame = self.last_frame;
        let markers = model::current_markers(&values, clip.as_ref().map(|(m, e)| model::Clip { markers: m, export_notes: e, last_frame }));
        self.exports = clip.as_ref().map(|(_, e)| e.clone()).unwrap_or_default();
        self.markers = clip.map(|(m, _)| m).unwrap_or_default();
        self.rows.sync(&markers);
        // Each row's fields and problem, from the editor's rows.
        let mut fields = HashMap::new();
        let mut problems = HashMap::new();
        {
            let e = editor.read(cx);
            for row in self.rows.iter() {
                let Some(id) = row.id() else { continue };
                let f = e.note_fields(id, row);
                let field_problem = [f.frame, f.action, f.param1, f.param2, f.link]
                    .into_iter()
                    .flatten()
                    .find_map(|i| e.states.get(i).and_then(|s| s.problem.clone()))
                    .or_else(|| f.linked.as_deref().filter(|_| self.has_clip).and_then(|l| model::link_problem(l, &self.exports)));
                problems.insert(row.key.clone(), field_problem);
                fields.insert(row.key.clone(), f);
            }
            self.add_blocked = model::add_slot(&|k| e.note_value(k, cx)).err();
            self.boundary_full = [true, false].map(|start| model::boundary_slot(start, &|k| e.note_value(k, cx)).is_none());
            self.category_full = [Lane::Fx, Lane::Sound].map(|lane| model::free_id(lane, &|k| e.note_value(k, cx)).is_none());
        }
        for key in self.rows.order.clone() {
            let field = problems.remove(&key).flatten();
            if let Some(row) = self.rows.by_key.get_mut(&key) {
                row.problem = model::problem_of(field, row, self.last_frame);
            }
        }
        self.fields = fields;
        if self.selected.as_ref().is_some_and(|s| self.rows.get(s).is_none()) {
            self.selected = None;
        }
        if self.drag.as_ref().is_some_and(|d| self.rows.get(&d.key).is_none()) {
            self.drag = None;
        }
        self.relist();
        self.sync_editors(&editor, window, cx);
        cx.notify();
    }

    /// The filter or the rows changed: the list's keys again, keeping the scroll where the count allows.
    fn relist(&mut self) {
        let shown = self.filter.shown(&self.rows);
        let (old, new) = (self.list.row_count(), shown.len());
        self.shown = shown;
        if old == new {
            self.list.remeasure();
        } else {
            self.list.splice(0, old, new);
        }
    }

    /// Filtering a row out must also disarm Delete and the retiming controls.
    fn refilter(&mut self, cx: &mut Context<Self>) {
        self.relist();
        if self.selected.as_ref().is_some_and(|key| !self.shown.contains(key)) {
            self.select(None, false, false, cx);
        }
    }

    /// The filter box emptied (a reveal or Show all widened the filter), once a window is at hand.
    fn empty_query(&mut self, cx: &mut Context<Self>) {
        self.filter.query.clear();
        let Some(q) = self.query.clone() else { return };
        cx.defer(move |cx| {
            let Some(window) = cx.active_window().or_else(|| cx.windows().first().copied()) else { return };
            window.update(cx, |_, window, cx| q.update(cx, |q, cx| q.set_value("", window, cx))).ok();
        });
    }

    /// The query and frame entry boxes, once a window is at hand.
    fn ensure_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.query.is_some() {
            return;
        }
        let query = cx.new(|cx| text_input("Filter actions, aliases, tags", window, cx));
        let goto = cx.new(|cx| text_input("Frame", window, cx));
        self._input_subs.push(cx.subscribe_in(&query, window, |d: &mut Dock, input, e: &TextInputEvent, _, cx| {
            if matches!(e, TextInputEvent::Change) {
                d.filter.query = input.read(cx).value().to_string();
                d.refilter(cx);
                cx.notify();
            }
        }));
        self._input_subs.push(cx.subscribe_in(&goto, window, |d: &mut Dock, input, e: &TextInputEvent, window, cx| {
            if let TextInputEvent::PressEnter { .. } = e {
                let typed = input.read(cx).value().to_string();
                if let Ok(f) = typed.trim().trim_start_matches(['F', 'f']).parse::<i32>() {
                    d.seek(f, cx);
                }
                input.update(cx, |i, cx| i.set_value("", window, cx));
                d.focus.focus(window, cx);
            }
        }));
        self.query = Some(query);
        self.goto = Some(goto);
    }

    /// Makes the fields' editors (the editor's own widgets) and each note's action picker, and brings them up to date.
    fn sync_editors(&mut self, editor: &Entity<AssetEditor>, window: &mut Window, cx: &mut Context<Self>) {
        let props: Vec<usize> = self.fields.values().flat_map(|f| [f.frame, f.param1, f.param2]).flatten().collect();
        // The deffile's titles for the action's parameters are the fields' placeholders (AP-NOTE-10).
        let names: Vec<(usize, String)> = self
            .fields
            .values()
            .flat_map(|f| [f.param1.map(|p| (p, f.param1_name.clone())), f.param2.map(|p| (p, f.param2_name.clone()))])
            .flatten()
            .collect();
        editor.update(cx, |e, cx| {
            for p in props {
                e.ensure_widget(p, window, cx);
            }
            for (p, name) in names {
                if let Some(Widget::Text(input)) = e.widgets.get(&p) {
                    input.update(cx, |input, cx| input.set_placeholder(name, window, cx));
                }
            }
        });
        for (key, f) in self.fields.clone() {
            let Some(action) = f.action else { continue };
            let (value, options, disabled) = {
                let e = editor.read(cx);
                let st = &e.states[action];
                let def = &e.form.props[action].def;
                let (opts, _) = super::form::choice_options(def, st);
                let disabled = st.disabled.then(|| SharedString::from(e.disabled_text()));
                (st.value.clone(), opts, disabled)
            };
            let actions: Vec<SharedString> = options.iter().map(|(v, _)| SharedString::from(v.clone())).collect();
            let labels: Vec<SharedString> = options.iter().map(|(_, l)| SharedString::from(l.clone())).collect();
            if let Some(p) = self.pickers.get(&key) {
                p.update(cx, |p, cx| {
                    p.set_actions(actions, labels, cx);
                    p.set_value(value, window, cx);
                    p.set_disabled(disabled, cx);
                });
                continue;
            }
            let recent = self.recent.clone();
            let groups: NoteGroups = Rc::new(move |actions: &[SharedString], filter: Option<&str>| {
                let list: Vec<String> = actions.iter().map(ToString::to_string).collect();
                recent.borrow().groups(&list, filter)
                    .into_iter()
                    .map(|(g, names)| {
                        let idx = names.iter().filter_map(|n| list.iter().position(|a| a == n)).collect();
                        (g.map(SharedString::from), idx)
                    })
                    .collect()
            });
            let picker = cx.new(|cx| {
                let mut p = NotePicker::new("Action", actions, labels, value, groups, window, cx);
                p.set_disabled(disabled, cx);
                p
            });
            let row = key.clone();
            self._picker_subs.push(cx.subscribe_in(&picker, window, move |d: &mut Dock, _, e: &NotePickerEvent, window, cx| {
                let NotePickerEvent::Pick(action) = e;
                let Some(p) = d.fields.get(&row).and_then(|f| f.action) else { return };
                let value = action.to_string();
                d.recent.borrow_mut().remember(&value);
                d.editor.update(cx, |e, cx| e.write(p, Some(value), false, window, cx)).ok();
                // Then the keyboard in the parameter the new action takes, once the rules have run.
                let (this, row) = (cx.entity(), row.clone());
                window.on_next_frame(move |window, cx| {
                    this.update(cx, |d, cx| {
                        if let Some(f) = d.fields.get(&row).filter(|f| f.show_param1)
                            && let Some(p) = f.param1
                        {
                            d.editor.update(cx, |e, cx| e.focus_widget(p, window, cx)).ok();
                        }
                    });
                });
            }));
            self.pickers.insert(key, picker);
        }
        self.pickers.retain(|k, _| self.fields.contains_key(k));
    }

    // ── Selection ────────────────────────────────────────────────────────────────────────────────────────────────

    /// Selects a note (AP-NOTE-14): `seek` also pauses the preview on its frame. `reveal` brings its row into view,
    /// widening the filter if it hid the row.
    pub(super) fn select(&mut self, key: Option<String>, seek: bool, reveal: bool, cx: &mut Context<Self>) {
        let key = key.filter(|k| self.rows.get(k).is_some());
        if key != self.selected {
            self.selected = key.clone();
            self.with_pane(cx, |p, cx| p.highlight_note(key.clone(), cx));
            self.list.remeasure();
        }
        let Some(key) = key else {
            cx.notify();
            return;
        };
        if reveal {
            if !self.shown.contains(&key) {
                let cue = self.rows.get(&key).is_some_and(NoteRow::is_read_only);
                self.filter = Filter { cues: if cue { Some(true) } else { self.filter.cues }, ..Filter::default() };
                self.empty_query(cx);
                self.relist();
            }
            if let Some(at) = self.shown.iter().position(|k| *k == key) {
                self.list.reveal(at);
            }
        }
        if seek
            && self.last_frame > 0
            && let Some(row) = self.rows.get(&key)
        {
            let frame = row.marker.frame.min(self.last_frame);
            self.with_pane(cx, |p, cx| p.seek_paused(frame, cx));
        }
        cx.notify();
    }

    /// A palette jump or an undo landed on a note's key (AP-NOTE-32): its row selected and shown.
    pub(super) fn reveal_property(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(row) = self.rows.row_for_property(key) else { return false };
        self.select(Some(row), false, true, cx);
        true
    }

    /// Ctrl+← →: the adjacent event in playing order, paused on.
    fn neighbour(&mut self, direction: i32, cx: &mut Context<Self>) {
        if let Some(next) = self.rows.neighbour(self.selected.as_deref(), self.frame, direction) {
            self.select(Some(next), true, true, cx);
        }
    }

    /// ↑ ↓: the row above or below in the list, paused on.
    fn walk(&mut self, direction: i32, cx: &mut Context<Self>) {
        if self.shown.is_empty() {
            return;
        }
        let at = self.selected.as_ref().and_then(|s| self.shown.iter().position(|k| k == s));
        let next = match at {
            Some(i) => (i as i32 + direction).clamp(0, self.shown.len() as i32 - 1) as usize,
            None if direction > 0 => 0,
            None => self.shown.len() - 1,
        };
        let key = self.shown[next].clone();
        self.select(Some(key), true, true, cx);
    }

    /// The keyboard into a note's first parameter, or its action (AP-NOTE-15); a cue's row is shown.
    pub(super) fn edit(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.select(Some(key.to_owned()), false, true, cx);
        let Some(f) = self.fields.get(key).cloned() else { return };
        let picker = self.pickers.get(key).cloned();
        let editor = self.editor.clone();
        // Once the row's editor is drawn.
        window.on_next_frame(move |window, cx| {
            if f.show_param1
                && let Some(p) = f.param1
            {
                editor.update(cx, |e, cx| e.focus_widget(p, window, cx)).ok();
            } else if let Some(picker) = picker {
                picker.read(cx).focus_handle(cx).focus(window, cx);
            }
        });
    }

    /// Whether the keyboard is in a field (an action's own, a picker, the filter or the frame entry): the editor's
    /// single keys then stay out of the way.
    fn typing(&self, window: &Window, cx: &App) -> bool {
        self.editor.upgrade().is_some_and(|e| e.read(cx).focused_prop(window, cx).is_some())
            || self.pickers.values().any(|p| p.read(cx).focus_handle(cx).contains_focused(window, cx))
            || [&self.query, &self.goto].into_iter().flatten().any(|i| i.read(cx).focus_handle(cx).is_focused(window))
    }

    // ── Edits ────────────────────────────────────────────────────────────────────────────────────────────────────

    fn write(&mut self, writes: Writes, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.note_writes(&writes, window, cx)).ok();
    }

    fn slot_value(&self, key: &str, cx: &App) -> String {
        self.editor.upgrade().map(|e| e.read(cx).note_value(key, cx)).unwrap_or_default()
    }

    /// An action at `frame` in the next free slot (AP-NOTE-15, -16), then the keyboard in it. `lane` picks the slot
    /// family (FX adds Play Fx); an ordinary add falls back to a sound slot once the general ones are full.
    pub(super) fn add(&mut self, lane: Lane, frame: i32, window: &mut Window, cx: &mut Context<Self>) {
        let read = |k: &str| self.slot_value(k, cx);
        let id = match lane {
            Lane::Notes => model::add_slot(&read).ok(),
            other => model::free_id(other, &read),
        };
        let Some(id) = id else { return };
        self.write(model::add(&id, lane, frame), window, cx);
        self.sync(window, cx);
        self.edit(&id, window, cx);
    }

    pub(super) fn add_at_playhead(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add(Lane::Notes, model::add_frame(self.frame), window, cx);
    }

    /// A boundary action on the clip's first or last frame.
    fn add_boundary(&mut self, start: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = model::boundary_slot(start, &|k| self.slot_value(k, cx)) else { return };
        self.write(model::add_boundary(&id, start), window, cx);
        self.sync(window, cx);
        self.edit(&id, window, cx);
    }

    /// Duplicate at playhead: the selected action's copy, in the next free slot, on the playhead's frame.
    fn duplicate(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(key).filter(|r| !r.is_read_only()).cloned() else { return };
        let Some(src) = row.id().map(str::to_owned) else { return };
        let Ok(id) = model::add_slot(&|k| self.slot_value(k, cx)) else { return };
        let v = |s: &str| self.slot_value(&format!("{src}{s}"), cx);
        let w = model::duplicate(&id, &v("action"), &v("actionparam1"), &v("actionparam2"), model::add_frame(self.frame), &row.name());
        self.write(w, window, cx);
        self.sync(window, cx);
        self.select(Some(id), false, true, cx);
    }

    /// Add linked action (AP-NOTE-19): a cue made into an entry action that names it, on its frame.
    fn add_from_export(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(key).filter(|r| r.is_read_only()).cloned() else { return };
        let Ok(id) = model::add_slot(&|k| self.slot_value(k, cx)) else { return };
        self.write(model::add_from_export(&id, &row), window, cx);
        self.sync(window, cx);
        self.edit(&id, window, cx);
    }

    fn link(&mut self, key: &str, export: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = self.rows.get(key).and_then(|r| model::link(r, export.as_deref())) {
            self.write(w, window, cx);
        }
    }

    /// Detach at current frame: the link cleared and the frame it plays on kept, in one step.
    fn detach(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = self.rows.get(key).and_then(model::detach) {
            self.write(w, window, cx);
        }
    }

    pub(super) fn remove(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = self.rows.get(key).and_then(model::remove) {
            self.write(w, window, cx);
        }
    }

    /// An action retimed to `frame`: its frame field takes it, one undo step (AP-NOTE-27, -28); the list reorders and
    /// the selection stays with the slot.
    fn retime(&mut self, key: &str, frame: i32, seek: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.fields.get(key).filter(|f| f.can_retime).cloned() else { return };
        let Some(p) = f.frame else { return };
        let value = model::retime_value(frame);
        self.editor.update(cx, |e, cx| e.write(p, Some(value), false, window, cx)).ok();
        self.select(Some(key.to_owned()), false, true, cx);
        if seek {
            self.with_pane(cx, |p, cx| p.retime_preview(frame, cx));
        }
    }

    fn nudge(&mut self, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.retimable() else { return };
        let Some(frame) = self.rows.get(&key).map(|r| r.marker.frame) else { return };
        let to = model::nudged(frame, delta, self.last_frame);
        if to != frame {
            self.retime(&key, to, true, window, cx);
        }
    }

    /// Move to playhead: the selected action onto the playhead's frame.
    fn move_to_playhead(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.retimable() else { return };
        let to = model::add_frame(self.frame);
        if self.rows.get(&key).is_some_and(|r| r.marker.frame != to) {
            self.retime(&key, to, false, window, cx);
        }
    }

    /// The selection, when it is an action whose frame can move.
    fn retimable(&self) -> Option<String> {
        self.selected.clone().filter(|s| self.fields.get(s).is_some_and(|f| f.can_retime))
    }

    // ── Drags ────────────────────────────────────────────────────────────────────────────────────────────────────

    fn begin_drag(&mut self, key: String, to: i32, via: Via, cx: &mut Context<Self>) {
        let Some(from) = self.rows.get(&key).map(|r| r.marker.frame) else { return };
        self.drag = Some(Drag { key, from, to, pose: self.frame, via });
        self.with_pane(cx, |p, cx| p.retime_preview(to, cx));
        cx.notify();
    }

    fn drag_to(&mut self, to: i32, cx: &mut Context<Self>) {
        let Some(d) = &mut self.drag else { return };
        if d.to == to {
            return;
        }
        d.to = to;
        self.with_pane(cx, |p, cx| p.retime_preview(to, cx));
        cx.notify();
    }

    /// The release: one write when the frame moved, and the preview paused on where it landed.
    fn finish_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.drag.take() else { return };
        if d.to != d.from {
            self.retime(&d.key, d.to, true, window, cx);
        } else {
            self.with_pane(cx, |p, cx| p.seek_paused(d.from, cx));
        }
        cx.notify();
    }

    /// Escape: nothing written, the pose put back.
    fn cancel_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.drag.take() else { return false };
        self.press = None;
        let pose = d.pose.round() as i32;
        self.with_pane(cx, |p, cx| p.retime_preview(pose, cx));
        cx.notify();
        true
    }

    // ── Transport ────────────────────────────────────────────────────────────────────────────────────────────────

    fn with_pane(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Pane, &mut Context<Pane>)) {
        if let Some(p) = self.pane.clone() {
            p.update(cx, f);
        }
    }

    fn seek(&mut self, frame: i32, cx: &mut Context<Self>) {
        if self.last_frame > 0 {
            let f = frame.clamp(0, self.last_frame);
            self.with_pane(cx, |p, cx| p.seek_paused(f, cx));
        }
    }

    /// Play around: from shortly before the selected action (else the playhead) to shortly after, then paused back on it.
    fn play_around(&mut self, cx: &mut Context<Self>) {
        let frame = self.selected.as_ref().and_then(|s| self.rows.get(s)).map_or(self.frame.round() as i32, |r| r.marker.frame);
        let frame = frame.clamp(0, self.last_frame.max(0));
        self.with_pane(cx, |p, cx| p.play_around(frame, cx));
    }

    fn audition(&mut self, key: &str, cx: &mut Context<Self>) {
        let key = key.to_owned();
        self.with_pane(cx, |p, cx| p.audition_note(&key, cx));
    }

    /// The menu for a row (AP-NOTE-18).
    fn menu_for(&self, key: &str, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let Some(row) = self.rows.get(key) else { return Vec::new() };
        let this = cx.entity().downgrade();
        let key = key.to_owned();
        let run = move |f: DockAction| {
            let this = this.clone();
            move |window: &mut Window, cx: &mut App| {
                let f = f.clone();
                this.update(cx, |d, cx| f(d, window, cx)).ok();
            }
        };
        let mut entries = Vec::new();
        if row.marker.sound_state == ap_audio::SoundState::Playable && let Some(pane) = &self.pane && crate::preview::anim_is_visible(self.record, cx) {
            let k = key.clone();
            entries.push(MenuEntry::item("Audition", run(Rc::new(move |d, _, cx| d.audition(&k, cx)))));
            entries.push(MenuEntry::submenu("Playback options", crate::preview::notes::review_menu(pane, Some((&key, row.marker.frame)), cx)));
        }
        if row.is_read_only() {
            let k = key.clone();
            let item = MenuEntry::item("Add linked action", run(Rc::new(move |d, w, cx| d.add_from_export(&k, w, cx))));
            entries.push(item.disabled(self.add_blocked.clone()));
            return entries;
        }
        let f = self.fields.get(&key).cloned().unwrap_or_default();
        if f.can_retime {
            entries.push(MenuEntry::item("Move to playhead", run(Rc::new(|d, w, cx| d.move_to_playhead(w, cx)))));
        }
        let k = key.clone();
        entries.push(
            MenuEntry::item("Duplicate at playhead", run(Rc::new(move |d, w, cx| d.duplicate(&k, w, cx))))
                .hint("Ctrl+Shift+D")
                .disabled(self.add_blocked.clone()),
        );
        if f.link.is_some() {
            entries.push(MenuEntry::Separator);
            let names = self.rows.export_names();
            let linked = f.linked.clone().unwrap_or_default();
            let items: Vec<MenuEntry> = names
                .iter()
                .map(|n| {
                    let (k, n2) = (key.clone(), n.clone());
                    MenuEntry::item(n.clone(), run(Rc::new(move |d, w, cx| d.link(&k, Some(n2.clone()), w, cx)))).checked(linked.eq_ignore_ascii_case(n))
                })
                .collect();
            entries.push(if items.is_empty() {
                MenuEntry::item("Link to cue", |_, _| {}).disabled(Some("The xanim exports no cues"))
            } else {
                MenuEntry::submenu("Link to cue", items)
            });
            let k = key.clone();
            entries.push(
                MenuEntry::item("Detach at current frame", run(Rc::new(move |d, w, cx| d.detach(&k, w, cx))))
                    .disabled(f.linked.is_none().then_some("It's on its own frame")),
            );
        }
        entries.push(MenuEntry::Separator);
        let k = key.clone();
        entries.push(MenuEntry::item("Delete note", run(Rc::new(move |d, w, cx| d.remove(&k, w, cx)))).hint("Del"));
        entries
    }
}

impl AssetEditor {
    /// A note's fields as the editor edits them (AP-NOTE-09, -10, -13, -20).
    pub(super) fn note_fields(&self, id: &str, row: &NoteRow) -> RowFields {
        let find = |suffix: &str| self.form.find(&format!("{id}{suffix}"));
        let has_frame = row.has_frame();
        let frame = if has_frame { find("frame") } else { None };
        let link = if has_frame { find("useexistingnote") } else { None };
        let action = find("action");
        let param1 = find("actionparam1");
        let param2 = find("actionparam2");
        let linked = link.map(|i| self.states[i].value.trim().to_owned()).filter(|v| !v.is_empty());
        let rules = self.overlay.is_some();
        let uses = |p: Option<usize>| model::uses_param(p.map(|i| self.states[i].hidden), rules);
        let title = |suffix: &str, fallback: &str| {
            self.overlay
                .as_ref()
                .and_then(|o| o.layout.as_ref())
                .and_then(|l| l.get(&format!("{id}{suffix}")))
                .and_then(|p| p.title.as_deref())
                .map(|t| t.trim().trim_end_matches(':').trim().to_owned())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| fallback.to_owned())
        };
        let action_state = action.map(|i| &self.states[i]);
        let added = action_state.is_some_and(|s| model::is_added(s.was.as_deref()));
        RowFields {
            frame,
            action,
            param1,
            param2,
            link,
            can_retime: frame.is_some_and(|i| !self.states[i].disabled) && linked.is_none(),
            linked,
            added,
            show_param1: !row.is_read_only() && uses(param1),
            show_param2: !row.is_read_only() && uses(param2),
            param1_name: title("actionparam1", "Parameter 1"),
            param2_name: title("actionparam2", "Parameter 2"),
            action_was: if added { None } else { action_state.and_then(|s| s.was.clone()) },
        }
    }

    /// A key's value as the field shows it: the row's (own, inherited or default), else the asset's, else empty.
    pub(super) fn note_value(&self, key: &str, cx: &App) -> String {
        match self.form.find(key) {
            Some(i) => self.states[i].value.clone(),
            None => self.document.read(cx).store.value(self.id, key).unwrap_or_default().to_owned(),
        }
    }

    /// Writes a note's values as one undo step (C# `SetValues`): keys already at their value are skipped; the status
    /// line names the step.
    pub(super) fn note_writes(&mut self, writes: &Writes, window: &mut Window, cx: &mut Context<Self>) {
        if self.stock.is_some() {
            return;
        }
        let values: Vec<(String, Option<String>)> = writes
            .values
            .iter()
            .filter(|(k, v)| self.note_value(k, cx) != *v)
            .map(|(k, v)| (k.clone(), Some(v.clone())))
            .collect();
        if values.is_empty() {
            return;
        }
        let (id, now) = (self.id, crate::clock::now());
        self.document.update(cx, |d, _| d.store.apply_step(id, &values, None, now));
        self.refresh(window, cx);
        self.document.update(cx, |_, cx| cx.notify());
        cx.emit(EditorEvent::Edited);
        cx.emit(EditorEvent::Status(writes.description.clone().into()));
    }
}
