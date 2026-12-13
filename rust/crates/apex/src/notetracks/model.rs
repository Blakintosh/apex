//! The notetracks dock's model, pure (C# `NotetrackDockViewModel` and `NotetrackRowViewModel`, AP-NOTE-05 to -20,
//! -28): one row per note, the entry's and the xanim's own together, kept by note across edits; the lanes shown; the
//! header's count; each note's problem; and the GDT writes that add, link and remove notes as one undo step each.

use std::collections::{HashMap, HashSet};

use ap_audio::notes;
use ap_audio::{NotetrackMarker, NotetrackSource};

/// The lanes, top to bottom (the order also breaks a tie between notes on one frame).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lane {
    Notes,
    FromAnim,
    Fx,
    Sound,
}

impl Lane {
    /// The custom-note prefix a note added on this lane takes.
    fn prefix(self) -> &'static str {
        match self {
            Lane::Fx => "fx_customnote",
            Lane::Sound => "sound_customnote",
            _ => "customnote",
        }
    }
}

/// An entry note's lane, from its id (AP-NOTE-06).
pub fn lane_of(id: &str) -> Lane {
    if id.starts_with("fx_") {
        Lane::Fx
    } else if id.starts_with("sound_") {
        Lane::Sound
    } else {
        Lane::Notes
    }
}

/// One note: an entry note (its fields edit through the asset's rows) or one the xanim exports (read-only).
#[derive(Clone, Debug, PartialEq)]
pub struct NoteRow {
    pub key: String,
    pub marker: NotetrackMarker,
    pub lane: Lane,
    /// What is wrong with it (a field's problem, or a frame past the clip's end).
    pub problem: Option<String>,
}

impl NoteRow {
    pub fn id(&self) -> Option<&str> {
        self.marker.id.as_deref()
    }

    pub fn is_read_only(&self) -> bool {
        self.lane == Lane::FromAnim
    }

    /// A custom note: it has its own frame and link keys (startup and shutdown notes sit on the clip's ends).
    pub fn has_frame(&self) -> bool {
        self.id().is_some_and(notes::has_frame)
    }

    /// The note's one name (AP-NOTE-04).
    pub fn name(&self) -> String {
        self.marker.name()
    }

    /// The frame where there is no field for it (AP-NOTE-09): "Start", "End", "↪ N" for a linked note, or the frame.
    pub fn frame_text(&self, linked: bool) -> String {
        match self.id() {
            Some(id) if id.contains("startupnote") => "Start".into(),
            Some(id) if id.contains("shutdownnote") => "End".into(),
            _ if linked => format!("↪ {}", self.marker.frame),
            _ => self.marker.frame.to_string(),
        }
    }

    /// An exported note's kind (AP-NOTE-11): the action its prefix stands for, else the part up to '#', or its name.
    pub fn export_action(&self) -> String {
        let label = &self.marker.label;
        if let Some(kind) = ap_audio::marker::export_kind(label) {
            return kind.to_owned();
        }
        match label.find('#') {
            Some(h) => label[..=h].to_owned(),
            None => label.clone(),
        }
    }

    /// An exported note's parameter: what follows '#'.
    pub fn export_param(&self) -> String {
        self.marker.label.split_once('#').map(|(_, r)| r.to_owned()).unwrap_or_default()
    }

    /// The hover tip: the note's description, plus its problem (AP-NOTE-29).
    pub fn tip(&self) -> String {
        match &self.problem {
            Some(p) => format!("{}\n⚠ {p}", self.marker.describe()),
            None => self.marker.describe(),
        }
    }
}

/// Whether an action parameter named `title` is a bone (a tag): the table gives it the Bone column.
pub fn is_bone_param(title: &str) -> bool {
    let t = title.to_ascii_lowercase();
    t.contains("bone") || t.split(|c: char| !c.is_alphanumeric()).any(|w| w == "tag")
}

/// The anim's loaded clip as its preview shows it: the timeline's markers, the xanim's own notes and its last frame.
#[derive(Clone, Copy, Debug)]
pub struct Clip<'a> {
    pub markers: &'a [NotetrackMarker],
    pub export_notes: &'a [(String, i32)],
    pub last_frame: i32,
}

/// The notes the dock lists (AP-NOTE-05): the entry's read from its values as they are now, and the xanim's own from
/// the clip. The preview rebuilds its markers only when it next hears of the store, which can be after the dock has
/// synced, so its entry notes may be a step behind (three adds once listed one row); one of them is taken only where
/// it still matches the entry, for the sound it looked up. With no clip, the entry's notes on an open-ended timeline.
pub fn current_markers(fields: &HashMap<String, String>, clip: Option<Clip<'_>>) -> Vec<NotetrackMarker> {
    let Some(clip) = clip else { return notes::read_gdt_notes(fields, &[], 10_000) };
    let mut out: Vec<NotetrackMarker> = clip.markers.iter().filter(|m| m.source == NotetrackSource::Export).cloned().collect();
    for m in notes::read_gdt_notes(fields, clip.export_notes, clip.last_frame) {
        let shown = clip.markers.iter().find(|p| {
            p.source == NotetrackSource::Gdt && p.id == m.id && p.frame == m.frame && p.action == m.action && p.param == m.param
        });
        out.push(shown.cloned().unwrap_or(m));
    }
    out
}

/// Every note, by key, and the table's order.
#[derive(Clone, Debug, Default)]
pub struct Rows {
    pub order: Vec<String>,
    pub by_key: HashMap<String, NoteRow>,
}

/// The rows the markers make: an entry note keyed by its id, an exported one by its name and frame (a second of the
/// same name on the same frame gets "#2").
fn wanted(markers: &[NotetrackMarker]) -> Vec<(String, NotetrackMarker, Lane)> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for m in markers {
        match (m.source, &m.id) {
            (NotetrackSource::Gdt, Some(id)) => out.push((id.clone(), m.clone(), lane_of(id))),
            (NotetrackSource::Export, _) => {
                let key = format!("export:{}@{}", m.label, m.frame);
                let n = seen.entry(key.clone()).or_default();
                *n += 1;
                out.push((if *n == 1 { key } else { format!("{key}#{n}") }, m.clone(), Lane::FromAnim));
            }
            _ => {}
        }
    }
    out
}

/// A row's place in playing order: frame, the entry's actions before exported cues, lane, then slot by number
/// (`customnote2` before `customnote10`) or the cue's key.
fn sort_key(r: &NoteRow) -> (i32, bool, Lane, String, usize, String) {
    let (prefix, n) = match r.id() {
        Some(id) => {
            let end = id.trim_end_matches(|c: char| c.is_ascii_digit()).len();
            (id[..end].to_owned(), id[end..].parse().unwrap_or(0))
        }
        None => (String::new(), 0),
    };
    (r.marker.frame, r.is_read_only(), r.lane, prefix, n, r.key.clone())
}

impl Rows {
    /// Brings the rows to `markers` (AP-NOTE-05): a row is kept per note (its marker replaced, so the selection follows
    /// its slot), and the list is in playing order: by frame, the entry's actions before the clip's own cues on a
    /// frame, then by slot. Returns whether the set or the order changed.
    pub fn sync(&mut self, markers: &[NotetrackMarker]) -> bool {
        let wanted = wanted(markers);
        let keep: HashSet<&str> = wanted.iter().map(|(k, _, _)| k.as_str()).collect();
        self.by_key.retain(|k, _| keep.contains(k.as_str()));
        for (key, marker, lane) in &wanted {
            match self.by_key.get_mut(key) {
                Some(row) => row.marker = marker.clone(),
                None => {
                    self.by_key.insert(key.clone(), NoteRow { key: key.clone(), marker: marker.clone(), lane: *lane, problem: None });
                }
            }
        }
        let mut order: Vec<String> = self.by_key.keys().cloned().collect();
        order.sort_by(|a, b| sort_key(&self.by_key[a]).cmp(&sort_key(&self.by_key[b])));
        let changed = order != self.order;
        self.order = order;
        changed
    }

    pub fn get(&self, key: &str) -> Option<&NoteRow> {
        self.by_key.get(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = &NoteRow> {
        self.order.iter().filter_map(|k| self.by_key.get(k))
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// The xanim's own notes, by name, for borrowing a frame (APE's Use Existing Note list).
    pub fn export_names(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.iter()
            .filter(|r| r.is_read_only())
            .map(|r| r.marker.label.clone())
            .filter(|l| seen.insert(l.to_lowercase()))
            .collect()
    }

    /// The note before or after `selected` (else the playhead `frame`) in playing order (AP-NOTE-28's Ctrl+← →).
    pub fn neighbour(&self, selected: Option<&str>, frame: f64, direction: i32) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut ordered: Vec<&NoteRow> = self.iter().collect();
        ordered.sort_by_key(|r| (r.marker.frame, r.lane));
        let next = match selected.and_then(|s| ordered.iter().position(|r| r.key == s)) {
            Some(at) if direction > 0 => ordered.get(at + 1),
            Some(at) => at.checked_sub(1).and_then(|i| ordered.get(i)),
            None if direction > 0 => ordered.iter().find(|r| f64::from(r.marker.frame) > frame + 1e-3),
            None => ordered.iter().rev().find(|r| f64::from(r.marker.frame) < frame - 1e-3),
        };
        next.map(|r| r.key.clone())
    }

    /// The row a property key belongs to (a palette jump or an undo landing on it, AP-NOTE-32).
    pub fn row_for_property(&self, key: &str) -> Option<String> {
        self.iter()
            .find(|r| {
                r.id().is_some_and(|id| {
                    key.len() > id.len()
                        && key.is_char_boundary(id.len())
                        && key[..id.len()].eq_ignore_ascii_case(id)
                        && !key.as_bytes()[id.len()].is_ascii_digit()
                })
            })
            .map(|r| r.key.clone())
    }
}

/// A note's problem (AP-NOTE-12): its first field problem, else a frame past the clip's last frame.
pub fn problem_of(field: Option<String>, row: &NoteRow, last_frame: i32) -> Option<String> {
    field.or_else(|| {
        (last_frame > 0 && !row.is_read_only() && row.marker.frame > last_frame)
            .then(|| format!("Frame {} is past the anim's last frame ({last_frame})", row.marker.frame))
    })
}

/// Where Add puts a note: the playhead, at least frame 1 (AP-NOTE-15).
pub fn add_frame(playhead: f64) -> i32 {
    (playhead.round() as i32).max(1)
}

/// The Add button's tip: where the note will land.
pub fn add_tip(playhead: f64) -> String {
    if playhead < 0.5 {
        "Add a sound note at frame 1 (Insert). For frame 0, choose Add start action under More actions.".into()
    } else {
        format!(
            "Add a sound note at the playhead, frame {} (Insert). Double-click the ruler to add one at another frame.",
            add_frame(playhead)
        )
    }
}

/// The first free note of `lane`'s kind (APE's next empty slot): its action empty or None. `action` reads a key.
pub fn free_id(lane: Lane, action: &dyn Fn(&str) -> String) -> Option<String> {
    if lane == Lane::FromAnim {
        return None;
    }
    free_slot(lane.prefix(), action)
}

/// Values to write as one undo step, and what the step is called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Writes {
    pub values: Vec<(String, String)>,
    pub description: String,
}

/// A note on `lane` at `frame` in slot `id` (AP-NOTE-15, -16): "Play Fx" on FX, "Sound" on the others.
pub fn add(id: &str, lane: Lane, frame: i32) -> Writes {
    let frame = frame.clamp(1, 10_000);
    let action = if lane == Lane::Fx { "Play Fx" } else { "Sound" };
    Writes {
        values: vec![
            (format!("{id}action"), action.into()),
            (format!("{id}frame"), frame.to_string()),
            (format!("{id}actionparam1"), String::new()),
            (format!("{id}actionparam2"), String::new()),
            (format!("{id}useexistingnote"), String::new()),
        ],
        description: format!("Added a {action} note at frame {frame}"),
    }
}

/// An exported note made into an entry note on its frame, borrowing it (AP-NOTE-19).
pub fn add_from_export(id: &str, export: &NoteRow) -> Writes {
    let label = &export.marker.label;
    let action = ap_audio::marker::export_kind(label).unwrap_or("Sound");
    Writes {
        values: vec![
            (format!("{id}action"), action.into()),
            (format!("{id}frame"), export.marker.frame.max(1).to_string()),
            (format!("{id}actionparam1"), export.export_param()),
            (format!("{id}actionparam2"), String::new()),
            (format!("{id}useexistingnote"), label.clone()),
        ],
        description: format!("Added {label} as a note"),
    }
}

/// A note put on an exported note's frame, or (with `None`) back on its own (AP-NOTE-20).
pub fn link(row: &NoteRow, export: Option<&str>) -> Option<Writes> {
    let id = row.id().filter(|_| row.has_frame())?;
    let name = row.name();
    Some(Writes {
        values: vec![(format!("{id}useexistingnote"), export.unwrap_or("").to_owned())],
        description: match export {
            Some(e) => format!("{name} on {e}'s frame"),
            None => format!("{name} on its own frame"),
        },
    })
}

/// Removing a note as APE does: its action back to None (AP-NOTE-17). Exported notes can't be removed.
pub fn remove(row: &NoteRow) -> Option<Writes> {
    let id = row.id().filter(|_| !row.is_read_only())?;
    Some(Writes { values: vec![(format!("{id}action"), "None".into())], description: format!("Removed {}", row.name()) })
}

/// A retimed frame as written (AP-NOTE-27): 1..10000.
pub fn retime_value(frame: i32) -> String {
    frame.clamp(1, 10_000).to_string()
}

/// Shift+← → on the lanes: the frame a nudge lands on, clamped 1..max(last, its frame) (AP-NOTE-28).
pub fn nudged(frame: i32, delta: i32, last_frame: i32) -> i32 {
    let top = if last_frame > 0 { last_frame.max(frame) } else { 10_000 };
    (frame + delta).clamp(1, top.max(1))
}

/// Whether the deffile's rules show a parameter field: no rules ran (both show), or the field is not hidden. A note
/// without that parameter shows none (AP-NOTE-10).
pub(super) fn uses_param(hidden: Option<bool>, rules_ran: bool) -> bool {
    hidden.is_some_and(|h| !rules_ran || !h)
}

/// A note added this session: its action was empty or None when the entry opened (AP-NOTE-13).
pub(super) fn is_added(was: Option<&str>) -> bool {
    was.is_some_and(|w| matches!(w.trim(), "" | "None"))
}

// ── The redesigned editor: counts, filters, slots and the writes it adds ─────────────────────────────────────────

/// The filter bar's counts: the entry's actions, the clip's exported cues, and actions with a problem.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub actions: usize,
    pub cues: usize,
    pub problems: usize,
}

impl Rows {
    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for r in self.by_key.values() {
            if r.is_read_only() {
                c.cues += 1;
            } else {
                c.actions += 1;
                c.problems += usize::from(r.problem.is_some());
            }
        }
        c
    }

}

/// What the list shows. The clip's own cues are collapsed while the entry has actions and shown for an export-only
/// clip, unless the user chose; the text matches across every slot prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub query: String,
    pub actions: bool,
    /// `None`: automatic (shown only when the entry has no actions).
    pub cues: Option<bool>,
    pub problems: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Filter { query: String::new(), actions: true, cues: None, problems: false }
    }
}

impl Filter {
    /// Whether the clip's own cues are listed.
    pub fn cues_shown(&self, counts: Counts) -> bool {
        self.cues.unwrap_or(counts.actions == 0)
    }

    /// Whether anything narrows the list beyond the automatic default.
    pub fn is_narrowed(&self) -> bool {
        !self.query.trim().is_empty() || !self.actions || self.problems || self.cues == Some(false)
    }

    /// Whether `row` is listed.
    pub fn passes(&self, row: &NoteRow, counts: Counts) -> bool {
        let scope = if row.is_read_only() { self.cues_shown(counts) && !self.problems } else { self.actions && (!self.problems || row.problem.is_some()) };
        scope && matches_query(row, &self.query)
    }

    /// The keys listed, in list order.
    pub fn shown(&self, rows: &Rows) -> Vec<String> {
        let counts = rows.counts();
        rows.iter().filter(|r| self.passes(r, counts)).map(|r| r.key.clone()).collect()
    }
}

/// Whether every word of `query` is in the row: its name, slot, action and family, parameter, or the cue's own name.
pub fn matches_query(row: &NoteRow, query: &str) -> bool {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return true;
    }
    let action = if row.is_read_only() { row.export_action() } else { row.marker.action.clone().unwrap_or_default() };
    let family = notes::group_of(&action).unwrap_or_default();
    let hay = format!(
        "{} {} {} {} {} {} {}",
        row.name(),
        row.id().unwrap_or_default(),
        action,
        family,
        row.marker.param.as_deref().unwrap_or_default(),
        row.marker.label,
        row.problem.as_deref().map_or("", |_| "problem"),
    )
    .to_lowercase();
    words.iter().all(|w| hay.contains(w.as_str()))
}

/// The first free slot of `prefix` (its action empty or None).
pub fn free_slot(prefix: &str, action: &dyn Fn(&str) -> String) -> Option<String> {
    (0..notes::capacity(prefix)).map(|i| format!("{prefix}{i}")).find(|id| {
        let a = action(&format!("{id}action"));
        let a = a.trim();
        a.is_empty() || a == "None"
    })
}

/// The slot a new ordinary action takes: a general note, else a sound note once the 50 general ones are used. The
/// error says why nothing can be added (the button's tip).
pub fn add_slot(action: &dyn Fn(&str) -> String) -> Result<String, String> {
    free_slot("customnote", action)
        .or_else(|| free_slot("sound_customnote", action))
        .ok_or_else(|| "All 50 notes and 20 sound notes are used: remove one to add another".to_owned())
}

pub fn boundary_slot(start: bool, action: &dyn Fn(&str) -> String) -> Option<String> {
    let (general, sound) = if start { ("startupnote", "sound_startupnote") } else { ("shutdownnote", "sound_shutdownnote") };
    free_slot(general, action).or_else(|| free_slot(sound, action))
}

/// A boundary action on the clip's first or last frame.
pub fn add_boundary(id: &str, start: bool) -> Writes {
    Writes {
        values: vec![(format!("{id}action"), "Sound".into()), (format!("{id}actionparam1"), String::new()), (format!("{id}actionparam2"), String::new())],
        description: format!("Added a Sound action at the {}", if start { "start" } else { "end" }),
    }
}

/// A copy of an action in slot `id` at `frame` (Duplicate at playhead): its action and parameters, its own frame.
pub fn duplicate(id: &str, action: &str, param1: &str, param2: &str, frame: i32, name: &str) -> Writes {
    let frame = frame.clamp(1, 10_000);
    Writes {
        values: vec![
            (format!("{id}action"), action.to_owned()),
            (format!("{id}frame"), frame.to_string()),
            (format!("{id}actionparam1"), param1.to_owned()),
            (format!("{id}actionparam2"), param2.to_owned()),
            (format!("{id}useexistingnote"), String::new()),
        ],
        description: format!("Duplicated {name} at frame {frame}"),
    }
}

/// A linked action made its own at the frame it plays on now, in one step: the link cleared and the frame kept.
pub fn detach(row: &NoteRow) -> Option<Writes> {
    let id = row.id().filter(|_| row.has_frame() && !row.is_read_only())?;
    let frame = row.marker.frame.clamp(1, 10_000);
    Some(Writes {
        values: vec![(format!("{id}useexistingnote"), String::new()), (format!("{id}frame"), frame.to_string())],
        description: format!("Detached {} at frame {frame}", row.name()),
    })
}

/// What is wrong with a link to the cue `linked`: no cue of that name, or several on different frames (the game takes
/// one; matching text alone never says which).
pub fn link_problem(linked: &str, exports: &[(String, i32)]) -> Option<String> {
    let mut frames: Vec<i32> = exports.iter().filter(|(n, _)| n.eq_ignore_ascii_case(linked)).map(|(_, f)| *f).collect();
    frames.sort_unstable();
    frames.dedup();
    match frames.len() {
        0 => Some(format!("Linked to {linked}, which the xanim doesn't export")),
        1 => None,
        _ => Some(format!(
            "Linked to {linked}, which the xanim exports on frames {}: choose one or detach",
            frames.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// The frame readout: "F23 / 79" (the last frame, not the count; the count is in the tip).
pub fn readout(frame: f64, last_frame: i32) -> String {
    if last_frame > 0 { format!("F{} / {last_frame}", frame.round() as i32) } else { "F\u{2014}".to_owned() }
}

/// The readout's tip: the clip's length in frames, then the transport's own label (time and rate).
pub fn readout_tip(last_frame: i32, label: &str) -> String {
    if last_frame > 0 { format!("{} frames  \u{b7}  {label}", last_frame + 1) } else { "The anim isn't loaded".to_owned() }
}

/// A row's frame as the list shows it outside the editor: Start, End, a linked "↪ 23", or the frame; a frame past the
/// clip carries the clip's end ("84 > 79").
pub fn frame_cell_text(row: &NoteRow, linked: bool, last_frame: i32) -> String {
    let t = row.frame_text(linked);
    if !row.is_read_only() && last_frame > 0 && row.marker.frame > last_frame && row.has_frame() { format!("{t} > {last_frame}") } else { t }
}

/// Where a row comes from, for its Source column.
pub fn source_text(row: &NoteRow, linked: bool) -> &'static str {
    if row.is_read_only() {
        "Anim"
    } else if linked {
        "Linked"
    } else {
        "GDT"
    }
}

/// The last four choices on this tab. The full list keeps each action in one place,
/// and typing a search always uses the usual action and family matches.
#[derive(Default)]
pub struct RecentActions(Vec<String>);

impl RecentActions {
    pub fn remember(&mut self, action: &str) {
        if !matches!(action, "" | "None") {
            self.0.retain(|a| a != action);
            self.0.insert(0, action.to_owned());
            self.0.truncate(4);
        }
    }

    pub fn groups(&self, actions: &[String], filter: Option<&str>) -> Vec<notes::ActionGroup> {
        let mut groups = notes::grouped(actions, filter);
        if filter.is_none() {
            let recent: Vec<_> = self.0.iter().filter(|a| actions.contains(a)).cloned().collect();
            if !recent.is_empty() {
                for (_, entries) in &mut groups {
                    entries.retain(|a| !recent.contains(a));
                }
                groups.retain(|(_, entries)| !entries.is_empty());
                groups.insert(0, (Some("Recent"), recent));
            }
        }
        groups
    }
}

/// Whether a row's action plays a sound the preview can audition.
pub fn can_audition(row: &NoteRow) -> bool {
    row.marker.is_sound()
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
