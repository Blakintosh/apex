//! The notetracks dock under an xanim's preview (C# `NotetrackDockViewModel`, `NotetrackDockView`, `NotetrackLanes`,
//! AP-NOTE): a transport, one timeline with a lane per kind of note, and one table of every note. Selection is shared
//! by the lanes and the table; only the lanes move the playhead. Adding, retiming, linking and removing notes write
//! the GDT keys xanim.awi lays out through the editor, each as one undo step; a note's fields are the editor's own
//! widgets, so they validate and undo like any field.
//!
//! Splits: `model` (pure rows, counts, writes), `layout` (pure lanes geometry), `view` (drawing and input).
//! A child of `editor` (by path), so it reads the editor's rows directly.

pub(super) mod layout;
pub(super) mod model;
mod view;

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use ap_audio::NotetrackMarker;
use ap_model::record::RecordId;
use titanium::actions::{FocusHandle, Focusable as _};
use titanium::note_picker::{NoteGroups, NotePicker, NotePickerEvent};
use titanium::prelude::*;

use super::{AssetEditor, EditorEvent};
use crate::editor::widgets::Widget;
use crate::preview::Pane;
use layout::{LaneMarker, Layout};
use model::{Lane, NoteRow, Rows, Writes};

/// The dock's height when nothing was saved, its least, and the preview's least above it (AP-ANIM-11).
pub const DOCK_DEFAULT: f32 = 340.;
pub const DOCK_MIN: f32 = 160.;
/// Folded to its transport row.
pub const DOCK_FOLDED: f32 = 40.;
/// The settings key: the dock's height is kept per asset type.
pub const DOCK_KEY: &str = "xanim";

/// A menu item's work on the dock.
type DockAction = Rc<dyn Fn(&mut Dock, &mut Window, &mut Context<Dock>)>;

/// What a table row edits through the editor: its properties (indices into the form) and what the rules say now.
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

/// A press on a marker, and the drag it may become.
#[derive(Clone, Debug)]
struct Press {
    key: String,
    frame: i32,
    can_retime: bool,
    x: f32,
    last_x: f32,
    drag_x: f32,
    parked: f64,
    drag: Option<i32>,
    snapped: Option<String>,
}

pub struct Dock {
    editor: WeakEntity<AssetEditor>,
    record: RecordId,
    pane: Option<Entity<Pane>>,
    _pane_sub: Option<Subscription>,
    rows: Rows,
    fields: HashMap<String, RowFields>,
    pickers: HashMap<String, Entity<NotePicker>>,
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
    // ── The lanes ──
    lanes: Vec<Lane>,
    lane_markers: Vec<LaneMarker>,
    layout: Option<Layout>,
    /// The lanes' own width as last drawn; the track is wider when its frames need it (`layout::content_width`).
    width: f32,
    /// The zoom (1 is the least width a frame gets) and how far the track is scrolled sideways.
    zoom: f32,
    scroll: f32,
    widths: HashMap<String, f32>,
    pub(super) focus: FocusHandle,
    pub(super) focus_root: FocusHandle,
    focus_visible: bool,
    key_lane: usize,
    hover: Option<String>,
    tip_shown: bool,
    tip_closed_at: u64,
    tip_timer: Option<Task<()>>,
    press: Option<Press>,
    scrubbing: bool,
    // ── The table ──
    list: FlowListState,
    can_add: bool,
    /// The dock body's height as last drawn: the lanes take it under the transport row (AP-NOTE-08).
    body_height: f32,
    /// The note list's width beside the timeline: the properties panel's above it, so the two line up and the
    /// panel's splitter sizes both. `None` while the panel is hidden.
    pub(crate) list_width: Option<f32>,
    /// The timeline's scroll bar: it follows `scroll`, and a drag on it moves `scroll` (`bar_at` is where they last
    /// agreed, so a move of the bar's own is told from one of the track's).
    hscroll: titanium::hscroll::HScroll,
    bar_at: f32,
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
            _picker_subs: Vec::new(),
            selected: None,
            frame: 0.,
            last_frame: 0,
            playing: false,
            looping: true,
            label: SharedString::default(),
            has_clip: false,
            markers: Vec::new(),
            lanes: model::lanes(false),
            lane_markers: Vec::new(),
            layout: None,
            width: 600.,
            zoom: 1.,
            scroll: 0.,
            widths: HashMap::new(),
            focus: cx.focus_handle().tab_index(0).tab_stop(true),
            focus_root: cx.focus_handle(),
            focus_visible: false,
            key_lane: 0,
            hover: None,
            tip_shown: false,
            tip_closed_at: 0,
            tip_timer: None,
            press: None,
            scrubbing: false,
            list: FlowListState::new(0),
            can_add: true,
            body_height: 0.,
            list_width: None,
            hscroll: titanium::hscroll::HScroll::new(),
            bar_at: 0.,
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
        let (view, markers) = {
            let p = pane.read(cx);
            (p.anim_view(), p.note_markers().map(<[_]>::to_vec))
        };
        if let Some(v) = &view {
            self.frame = v.frame;
            self.playing = v.playing;
            self.looping = v.looping;
            self.label = v.label.clone();
        }
        if self.playing {
            self.reveal_playhead();
        }
        let clip = markers.is_some();
        let last = view.as_ref().map_or(0, |v| if clip { v.last_frame } else { 0 });
        if clip != self.has_clip || last != self.last_frame || markers.as_ref().is_some_and(|m| *m != self.markers) {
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

    /// Brings the rows, the lanes and the fields to the entry and the timeline (AP-NOTE-05): after an edit, a rule
    /// run, a clip loading.
    pub(super) fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_pane(cx);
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
        let fields: HashMap<String, String> = {
            let e = editor.read(cx);
            e.document.read(cx).store.effective_values(e.id).iter().map(|(k, v)| (k.to_owned(), v.clone())).collect()
        };
        let last_frame = self.last_frame;
        let markers = model::current_markers(
            &fields,
            clip.as_ref().map(|(m, e)| model::Clip { markers: m, export_notes: e, last_frame }),
        );
        self.markers = clip.map(|(m, _)| m).unwrap_or_default();
        let changed = self.rows.sync(&markers);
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
                    .find_map(|i| e.states.get(i).and_then(|s| s.problem.clone()));
                problems.insert(row.key.clone(), field_problem);
                fields.insert(row.key.clone(), f);
            }
            self.can_add = model::free_id(Lane::Notes, &|k| e.note_value(k, cx)).is_some();
        }
        for key in self.rows.order.clone() {
            let field = problems.remove(&key).flatten();
            if let Some(row) = self.rows.by_key.get_mut(&key) {
                row.problem = model::problem_of(field, row, self.last_frame);
            }
        }
        self.fields = fields;
        if changed {
            self.list.reset(self.rows.len());
            if self.selected.as_ref().is_some_and(|s| self.rows.get(s).is_none()) {
                self.selected = None;
            }
        }
        self.lanes = model::lanes(self.rows.has_export());
        self.key_lane = self.key_lane.min(self.lanes.len().saturating_sub(1));
        self.lane_markers = self
            .rows
            .iter()
            .map(|r| LaneMarker {
                key: r.key.clone(),
                frame: r.marker.frame,
                lane: r.lane,
                text: r.name(),
                read_only: r.is_read_only(),
                can_retime: self.fields.get(&r.key).is_some_and(|f| f.can_retime),
                problem: r.problem.is_some(),
                silent: r.marker.is_silent(),
                kind: r.kind(),
                tip: r.tip(),
            })
            .collect();
        self.layout = None;
        self.sync_editors(&editor, window, cx);
        cx.notify();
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
            let groups: NoteGroups = Rc::new(|actions: &[SharedString], filter: Option<&str>| {
                let list: Vec<String> = actions.iter().map(ToString::to_string).collect();
                ap_audio::notes::grouped(&list, filter)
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
                d.editor.update(cx, |e, cx| e.write(p, Some(value), false, window, cx)).ok();
            }));
            self.pickers.insert(key, picker);
        }
        self.pickers.retain(|k, _| self.fields.contains_key(k));
    }

    // ── Selection ────────────────────────────────────────────────────────────────────────────────────────────────

    /// Selects a note (AP-NOTE-14): `seek` also puts the playhead on its frame, paused (the lanes do; the table
    /// never does). `reveal` brings its row into view.
    pub(super) fn select(&mut self, key: Option<String>, seek: bool, reveal: bool, cx: &mut Context<Self>) {
        let key = key.filter(|k| self.rows.get(k).is_some());
        if key != self.selected {
            self.selected = key.clone();
            if let Some(l) = key.as_ref().and_then(|k| self.rows.get(k)).and_then(|r| self.lanes.iter().position(|l| *l == r.lane)) {
                self.key_lane = l;
            }
        }
        let Some(key) = key else {
            cx.notify();
            return;
        };
        if reveal && let Some(at) = self.rows.order.iter().position(|k| *k == key) {
            self.list.reveal(at);
        }
        if seek
            && self.last_frame > 0
            && let (Some(pane), Some(row)) = (self.pane.clone(), self.rows.get(&key))
        {
            let frame = row.marker.frame;
            pane.update(cx, |p, cx| p.seek_paused(frame, cx));
        }
        cx.notify();
    }

    /// A palette jump or an undo landed on a note's key (AP-NOTE-32): its row selected and shown.
    pub(super) fn reveal_property(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(row) = self.rows.row_for_property(key) else { return false };
        self.select(Some(row), false, true, cx);
        true
    }

    /// Ctrl+← → on the lanes.
    fn neighbour(&mut self, direction: i32, cx: &mut Context<Self>) {
        if let Some(next) = self.rows.neighbour(self.selected.as_deref(), self.frame, direction) {
            self.select(Some(next), true, true, cx);
        }
    }

    /// The keyboard into a note's first parameter, or its action (AP-NOTE-15); an exported note's row is shown.
    pub(super) fn edit(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.select(Some(key.to_owned()), false, true, cx);
        let Some(f) = self.fields.get(key).cloned() else { return };
        let picker = self.pickers.get(key).cloned();
        let editor = self.editor.clone();
        // Once the row is drawn.
        window.defer(cx, move |window, cx| {
            if f.show_param1
                && let Some(p) = f.param1
            {
                editor.update(cx, |e, cx| e.focus_widget(p, window, cx)).ok();
            } else if let Some(picker) = picker {
                picker.read(cx).focus_handle(cx).focus(window, cx);
            }
        });
    }

    // ── Edits ────────────────────────────────────────────────────────────────────────────────────────────────────

    fn write(&mut self, writes: Writes, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.note_writes(&writes, window, cx)).ok();
    }

    /// A note on `lane` at `frame` in the next free slot (AP-NOTE-15, -16), then the keyboard in it.
    pub(super) fn add(&mut self, lane: Lane, frame: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.upgrade() else { return };
        let Some(id) = model::free_id(lane, &|k| editor.read(cx).note_value(k, cx)) else { return };
        self.write(model::add(&id, lane, frame), window, cx);
        self.sync(window, cx);
        self.edit(&id, window, cx);
    }

    /// Insert: at the playhead on `lane`; on From anim the selected export as a note, else a note on Notes.
    fn add_on_lane(&mut self, lane: Lane, window: &mut Window, cx: &mut Context<Self>) {
        let at = model::add_frame(self.frame);
        if lane == Lane::FromAnim {
            match self.selected.clone().filter(|k| self.rows.get(k).is_some_and(NoteRow::is_read_only)) {
                Some(k) => self.add_from_export(&k, window, cx),
                None => self.add(Lane::Notes, at, window, cx),
            }
        } else {
            self.add(lane, at, window, cx);
        }
    }

    pub(super) fn add_at_playhead(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add(Lane::Notes, model::add_frame(self.frame), window, cx);
    }

    /// Add as note (AP-NOTE-19).
    fn add_from_export(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.upgrade() else { return };
        let Some(row) = self.rows.get(key).filter(|r| r.is_read_only()).cloned() else { return };
        let Some(id) = model::free_id(Lane::Notes, &|k| editor.read(cx).note_value(k, cx)) else { return };
        self.write(model::add_from_export(&id, &row), window, cx);
        self.sync(window, cx);
        self.edit(&id, window, cx);
    }

    fn link(&mut self, key: &str, export: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = self.rows.get(key).and_then(|r| model::link(r, export.as_deref())) {
            self.write(w, window, cx);
        }
    }

    pub(super) fn remove(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = self.rows.get(key).and_then(model::remove) {
            self.write(w, window, cx);
        }
    }

    /// A marker dragged or nudged to `frame`: its frame field takes it (AP-NOTE-27, -28).
    fn retime(&mut self, key: &str, frame: i32, seek: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.fields.get(key).filter(|f| f.can_retime).cloned() else { return };
        let Some(p) = f.frame else { return };
        let value = model::retime_value(frame);
        self.editor.update(cx, |e, cx| e.write(p, Some(value), false, window, cx)).ok();
        self.select(Some(key.to_owned()), false, false, cx);
        if seek && let Some(pane) = self.pane.clone() {
            pane.update(cx, |p, cx| p.seek_paused(frame, cx));
        }
    }

    fn nudge(&mut self, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.selected.clone() else { return };
        if !self.fields.get(&key).is_some_and(|f| f.can_retime) {
            return;
        }
        let Some(frame) = self.rows.get(&key).map(|r| r.marker.frame) else { return };
        let to = model::nudged(frame, delta, self.last_frame);
        if to != frame {
            self.retime(&key, to, true, window, cx);
        }
    }

    /// The note menu (AP-NOTE-18) for `key`.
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
        if row.is_read_only() {
            let k = key.clone();
            let item = MenuEntry::item("Add as note", run(Rc::new(move |d, w, cx| d.add_from_export(&k, w, cx))));
            return vec![item.disabled((!self.can_add).then_some("All 50 notes are used"))];
        }
        let mut entries = Vec::new();
        if let Some(f) = self.fields.get(&key).filter(|f| f.link.is_some()) {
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
                MenuEntry::item("Use existing note", |_, _| {}).disabled(Some("The xanim exports no notes"))
            } else {
                MenuEntry::submenu("Use existing note", items)
            });
            let k = key.clone();
            entries.push(
                MenuEntry::item("Use its own frame", run(Rc::new(move |d, w, cx| d.link(&k, None, w, cx))))
                    .disabled(f.linked.is_none().then_some("It's on its own frame")),
            );
            entries.push(MenuEntry::Separator);
        }
        let k = key.clone();
        entries.push(MenuEntry::item("Remove note", run(Rc::new(move |d, w, cx| d.remove(&k, w, cx)))));
        entries
    }

    // ── The hover tip (AP-NOTE-29) ───────────────────────────────────────────────────────────────────────────────

    fn set_hover(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        if key == self.hover {
            return;
        }
        let was_open = self.tip_shown;
        self.close_tip();
        self.hover = key;
        cx.notify();
        if self.hover.is_none() {
            return;
        }
        // From one marker's tip to the next it shows at once, as Windows does between neighbouring tips.
        if was_open || crate::clock::now().0.saturating_sub(self.tip_closed_at) < 700 {
            self.tip_shown = true;
            return;
        }
        self.tip_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            this.update(cx, |d, cx| {
                if d.hover.is_some() && d.press.is_none() && !d.scrubbing {
                    d.tip_shown = true;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn close_tip(&mut self) {
        self.tip_timer = None;
        if self.tip_shown {
            self.tip_shown = false;
            self.tip_closed_at = crate::clock::now().0;
        }
    }

    // ── Transport ────────────────────────────────────────────────────────────────────────────────────────────────

    fn with_pane(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Pane, &mut Context<Pane>)) {
        if let Some(p) = self.pane.clone() {
            p.update(cx, f);
        }
    }
}

impl AssetEditor {
    /// A note's fields as the dock edits them (AP-NOTE-09, -10, -13, -20).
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
