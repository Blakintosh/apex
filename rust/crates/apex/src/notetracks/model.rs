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
    pub fn name(self) -> &'static str {
        match self {
            Lane::Notes => "Notes",
            Lane::FromAnim => "From anim",
            Lane::Fx => "FX",
            Lane::Sound => "Sound",
        }
    }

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

/// The lanes shown: From anim only when the xanim has notes of its own (AP-NOTE-06).
pub fn lanes(has_export: bool) -> Vec<Lane> {
    if has_export { vec![Lane::Notes, Lane::FromAnim, Lane::Fx, Lane::Sound] } else { vec![Lane::Notes, Lane::Fx, Lane::Sound] }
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

    pub fn track_text(&self) -> &'static str {
        self.lane.name()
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

/// What a note does, for the colour of its chip's stripe: a sound, a rumble, any other (script) notify, or one the
/// xanim carries itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    Sound,
    Rumble,
    Notify,
    FromAnim,
}

impl NoteKind {
    /// An entry note's kind from its GDT action ("Sound", "Rumble", "Self Notify", "Play Fx"...).
    pub fn of_action(action: Option<&str>) -> NoteKind {
        let a = action.unwrap_or_default().to_ascii_lowercase();
        if a.contains("sound") {
            NoteKind::Sound
        } else if a.contains("rumble") {
            NoteKind::Rumble
        } else {
            NoteKind::Notify
        }
    }
}

/// Whether an action parameter named `title` is a bone (a tag): the table gives it the Bone column.
pub fn is_bone_param(title: &str) -> bool {
    let t = title.to_ascii_lowercase();
    t.contains("bone") || t.split(|c: char| !c.is_alphanumeric()).any(|w| w == "tag")
}

impl NoteRow {
    /// The kind of the note's chip.
    pub fn kind(&self) -> NoteKind {
        if self.is_read_only() { NoteKind::FromAnim } else { NoteKind::of_action(self.marker.action.as_deref()) }
    }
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

impl Rows {
    /// Brings the rows to `markers` (AP-NOTE-05): a row is kept per note (its marker replaced), and the order changes
    /// only when notes come or go, a new one spliced in where its frame puts it. Returns whether the set changed.
    pub fn sync(&mut self, markers: &[NotetrackMarker]) -> bool {
        let wanted = wanted(markers);
        let same = wanted.len() == self.by_key.len() && wanted.iter().all(|(k, _, _)| self.by_key.contains_key(k));
        for (key, marker, lane) in &wanted {
            match self.by_key.get_mut(key) {
                Some(row) => row.marker = marker.clone(),
                None => {
                    self.by_key.insert(key.clone(), NoteRow { key: key.clone(), marker: marker.clone(), lane: *lane, problem: None });
                }
            }
        }
        if same {
            return false;
        }
        let keep: HashSet<&str> = wanted.iter().map(|(k, _, _)| k.as_str()).collect();
        self.by_key.retain(|k, _| keep.contains(k.as_str()));
        let mut ordered: Vec<&(String, NotetrackMarker, Lane)> = wanted.iter().collect();
        ordered.sort_by_key(|(_, m, lane)| (m.frame, *lane));
        if self.order.is_empty() || ordered.is_empty() {
            self.order = ordered.into_iter().map(|(k, _, _)| k.clone()).collect();
            return true;
        }
        self.order.retain(|k| keep.contains(k.as_str()));
        let present: HashSet<String> = self.order.iter().cloned().collect();
        for (key, marker, lane) in ordered {
            if present.contains(key) {
                continue;
            }
            let at = self
                .order
                .iter()
                .position(|k| {
                    let r = &self.by_key[k];
                    !(r.marker.frame < marker.frame || (r.marker.frame == marker.frame && r.lane <= *lane))
                })
                .unwrap_or(self.order.len());
            self.order.insert(at, key.clone());
        }
        true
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

    pub fn has_export(&self) -> bool {
        self.by_key.values().any(NoteRow::is_read_only)
    }

    /// The header's count and its tip (AP-NOTE-07).
    pub fn count(&self) -> (String, String) {
        let total = self.by_key.len();
        let gdt = self.by_key.values().filter(|r| !r.is_read_only()).count();
        let text = if total > 0 { total.to_string() } else { String::new() };
        (text, format!("{} in the GDT entry, {} exported in the xanim", count(gdt, "note"), count(total - gdt, "note")))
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

fn count(n: usize, word: &str) -> String {
    if n == 1 { format!("1 {word}") } else { format!("{n} {word}s") }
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
        "Add a sound note at frame 1, the first a note can use (Insert). Double-click a lane to add one at that frame.".into()
    } else {
        format!(
            "Add a sound note at the playhead, frame {} (Insert). Double-click a lane to add one at that frame.",
            add_frame(playhead)
        )
    }
}

/// The first free note of `lane`'s kind (APE's next empty slot): its action empty or None. `action` reads a key.
pub fn free_id(lane: Lane, action: &dyn Fn(&str) -> String) -> Option<String> {
    if lane == Lane::FromAnim {
        return None;
    }
    let prefix = lane.prefix();
    (0..notes::capacity(prefix)).map(|i| format!("{prefix}{i}")).find(|id| {
        let a = action(&format!("{id}action"));
        let a = a.trim();
        a.is_empty() || a == "None"
    })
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

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
