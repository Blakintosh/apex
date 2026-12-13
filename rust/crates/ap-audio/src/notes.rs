//! The GDT notetrack model and the action picker's groups (C# `GdtNotetracks` and `NoteActions`, AP-NOTE-01 to
//! AP-NOTE-04, AP-NOTE-34).

use std::collections::{HashMap, HashSet};

use crate::marker::{NotetrackMarker, NotetrackSource, SoundState};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Normal,
    Startup,
    Shutdown,
}

/// (prefix, count, kind, APE's category title) exactly as xanim.awi's AddNoteTrackCategory calls.
const CATEGORIES: [(&str, usize, Kind, &str); 9] = [
    ("customnote", 50, Kind::Normal, "Note"),
    ("startupnote", 10, Kind::Startup, "Startup note"),
    ("shutdownnote", 10, Kind::Shutdown, "Shutdown note"),
    ("fx_customnote", 20, Kind::Normal, "FX note"),
    ("fx_startupnote", 10, Kind::Startup, "FX startup note"),
    ("fx_shutdownnote", 10, Kind::Shutdown, "FX shutdown note"),
    ("sound_customnote", 20, Kind::Normal, "Sound note"),
    ("sound_startupnote", 10, Kind::Startup, "Sound startup note"),
    ("sound_shutdownnote", 10, Kind::Shutdown, "Sound shutdown note"),
];

/// True for the keys [`read_gdt_notes`] uses: `<prefix><i>` followed by `action`, `frame`, `useexistingnote` or
/// `actionparam1` / `actionparam2`.
#[must_use]
pub fn is_notetrack_key(key: &str) -> bool {
    for (prefix, count, _, _) in CATEGORIES {
        let Some(rest) = key.strip_prefix(prefix) else { continue };
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            continue;
        }
        let Ok(n) = rest[..digits].parse::<usize>() else { continue };
        if n >= count {
            continue;
        }
        if matches!(&rest[digits..], "action" | "frame" | "useexistingnote" | "actionparam1" | "actionparam2") {
            return true;
        }
    }
    false
}

/// How many notes of `prefix` an entry holds (xanim.awi's MAX_* for it); 0 for an unknown prefix.
#[must_use]
pub fn capacity(prefix: &str) -> usize {
    CATEGORIES.iter().find(|c| c.0 == prefix).map_or(0, |c| c.1)
}

/// The prefix of a note id (`fx_customnote3` is `fx_customnote`), or `None` for anything else.
#[must_use]
pub fn prefix_of(id: &str) -> Option<&str> {
    let end = id.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if end == id.len() || end == 0 {
        return None;
    }
    let prefix = &id[..end];
    (capacity(prefix) > 0).then_some(prefix)
}

/// True for a note placed by its own frame (a custom note); startup and shutdown notes sit on the clip's ends.
#[must_use]
pub fn has_frame(id: &str) -> bool {
    prefix_of(id).is_some_and(|p| CATEGORIES.iter().any(|c| c.0 == p && c.2 == Kind::Normal))
}

/// The actions that start a sound (xanim.awi gives each a "Sound Alias" first parameter).
#[must_use]
pub fn is_sound_action(action: &str) -> bool {
    matches!(action, "Sound" | "2D Sound" | "Vox" | "Start looping sound")
}

/// The actions that stop a sound by alias (xanim.awi gives each a "Sound Alias" first parameter): the preview
/// silences that alias's sounds, looping or not.
#[must_use]
pub fn is_stop_sound_action(action: &str) -> bool {
    matches!(action, "Stop Sound" | "Stop looping sound")
}

/// The used actions of an xanim entry (any whose action is set and not "None"), placed on the clip's frames.
/// `export_notes` resolves `useexistingnote`; `last_frame` places shutdown notes.
#[must_use]
pub fn read_gdt_notes(
    fields: &HashMap<String, String>,
    export_notes: &[(String, i32)],
    last_frame: i32,
) -> Vec<NotetrackMarker> {
    let get = |k: &str| fields.get(k).map_or("", |v| v.trim());
    let mut markers = Vec::new();
    for (prefix, count, kind, title) in CATEGORIES {
        for i in 0..count {
            let id = format!("{prefix}{i}");
            let action = get(&format!("{id}action"));
            if action.is_empty() || action == "None" {
                continue;
            }
            let frame = match kind {
                Kind::Startup => 0,
                Kind::Shutdown => last_frame,
                Kind::Normal => normal_frame(fields, &id, export_notes),
            };
            let param = get(&format!("{id}actionparam1"));
            // A custom note keeps its own frame even past the clip's end (the dock draws it at the edge and flags it);
            // startup and shutdown notes sit on the ends by definition.
            let frame = if kind == Kind::Normal { frame.max(0) } else { frame.clamp(0, last_frame.max(0)) };
            let mut m = NotetrackMarker::new(frame, format!("{title} {}", i + 1), NotetrackSource::Gdt);
            m.action = Some(action.to_owned());
            m.param = (!param.is_empty()).then(|| param.to_owned());
            m.sound_state =
                if is_sound_action(action) && !param.is_empty() { SoundState::Pending } else { SoundState::None };
            m.id = Some(id);
            markers.push(m);
        }
    }
    markers
}

fn normal_frame(fields: &HashMap<String, String>, id: &str, export_notes: &[(String, i32)]) -> i32 {
    // useexistingnote names an exported notetrack; its frame wins (xanim.awi disables <id>frame while it is set).
    let linked = fields.get(&format!("{id}useexistingnote")).map_or("", |v| v.trim());
    if !linked.is_empty()
        && let Some((_, frame)) = export_notes.iter().find(|(n, _)| n.eq_ignore_ascii_case(linked))
    {
        return *frame;
    }
    // AddEntry_Int(<id>frame, 1, 1, 10000): unset reads as the default, 1.
    fields.get(&format!("{id}frame")).and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(1)
}

/// Exported notetracks as markers (frames as the reader gives them, relative to the clip's first frame).
#[must_use]
pub fn export_markers(notes: &[(String, i32)], last_frame: i32) -> Vec<NotetrackMarker> {
    notes
        .iter()
        .map(|(name, frame)| {
            NotetrackMarker::new((*frame).clamp(0, last_frame.max(0)), name.clone(), NotetrackSource::Export)
        })
        .collect()
}

/// The groups in the order the picker lists them.
pub const GROUP_ORDER: [&str; 11] =
    ["Sound", "FX", "Exploder", "Weapon", "Clip", "Camera", "Model", "Notify", "Script", "Graphic content", "Other"];

/// The group an action's name puts it in; `None` for None (the picker lists it on its own).
#[must_use]
pub fn group_of(action: &str) -> Option<&'static str> {
    if action.is_empty() || action.eq_ignore_ascii_case("None") {
        return None;
    }
    let lower = action.to_lowercase();
    let has = |w: &str| lower.contains(&w.to_lowercase());
    Some(if has("Graphic Content") {
        "Graphic content"
    } else if has("Script") {
        "Script"
    } else if has("Sound") || action.eq_ignore_ascii_case("Vox") {
        "Sound"
    } else if has("Exploder") {
        "Exploder"
    } else if has("Fx") || has("Light") {
        "FX"
    } else if has("Clip") {
        "Clip"
    } else if has("Weapon") || has("Offhand") || has("Firing") || has("Rumble") {
        "Weapon"
    } else if has("Timescale") || has("FOV") || has("Focal") || has("Blur") || has("Blackscreen") {
        "Camera"
    } else if has("Bone") || has("Model") || has("Shader") {
        "Model"
    } else if has("Notify") {
        "Notify"
    } else {
        "Other"
    })
}

/// One group of the picker: `None` for the None action on its own.
pub type ActionGroup = (Option<&'static str>, Vec<String>);

/// `actions` as the picker lists them: None first (on its own), then each group in [`GROUP_ORDER`], each keeping the
/// deffile's order. Only actions whose name contains every word of `filter` (or whose group name does) are kept;
/// groups left empty are dropped.
#[must_use]
pub fn grouped(actions: &[String], filter: Option<&str>) -> Vec<ActionGroup> {
    let words: Vec<String> =
        filter.unwrap_or("").split(' ').filter(|w| !w.is_empty()).map(|w| w.trim().to_lowercase()).collect();
    let keeps = |action: &str, group: Option<&str>| {
        words.iter().all(|w| {
            action.to_lowercase().contains(w.as_str()) || group.is_some_and(|g| g.to_lowercase().contains(w.as_str()))
        })
    };
    let mut by_group: HashMap<&'static str, Vec<String>> = HashMap::new();
    let mut none = Vec::new();
    let mut seen = HashSet::new();
    for action in actions {
        if !seen.insert(action.as_str()) {
            continue;
        }
        let group = group_of(action);
        if !keeps(action, group) {
            continue;
        }
        match group {
            None => none.push(action.clone()),
            Some(g) => by_group.entry(g).or_default().push(action.clone()),
        }
    }
    let mut result = Vec::new();
    if !none.is_empty() {
        result.push((None, none));
    }
    for g in GROUP_ORDER {
        if let Some(list) = by_group.remove(g) {
            result.push((Some(g), list));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    #[test]
    fn ap_note_01_capacities_and_keys_follow_xanim_awi() {
        assert_eq!(capacity("customnote"), 50);
        assert_eq!(capacity("sound_customnote"), 20);
        assert_eq!(capacity("fx_shutdownnote"), 10);
        assert_eq!(capacity("nope"), 0);
        assert!(is_notetrack_key("customnote49frame"));
        assert!(!is_notetrack_key("customnote50frame"));
        assert!(is_notetrack_key("fx_startupnote3actionparam2"));
        assert!(!is_notetrack_key("customnote3other"));
        assert!(!is_notetrack_key("customnoteframe"));
        assert_eq!(prefix_of("fx_customnote3"), Some("fx_customnote"));
        assert_eq!(prefix_of("customnote"), None);
        assert_eq!(prefix_of("3"), None);
        assert!(has_frame("customnote3") && !has_frame("startupnote3") && !has_frame("zzz1"));
    }

    #[test]
    fn ap_note_02_frames_follow_the_kind_and_a_link_wins() {
        let f = fields(&[
            ("customnote0action", "Sound"),
            ("customnote0actionparam1", " wpn_fire "),
            ("customnote0frame", "12"),
            ("customnote1action", "Play Fx"),
            ("customnote1frame", "junk"),
            ("customnote2action", "Sound"),
            ("customnote2frame", "5"),
            ("customnote2useexistingnote", "RELOAD"),
            ("startupnote0action", "Show Weapon"),
            ("shutdownnote0action", "Hide Weapon"),
            ("sound_customnote0action", "None"),
            ("customnote3action", ""),
            ("customnote4action", "Sound"),
            ("customnote4frame", "-3"),
        ]);
        let notes = vec![("reload".to_owned(), 30)];
        let m = read_gdt_notes(&f, &notes, 20);
        let by = |label: &str| m.iter().find(|m| m.label == label).expect(label);
        assert_eq!(by("Note 1").frame, 12);
        assert_eq!(by("Note 1").param.as_deref(), Some("wpn_fire"));
        assert_eq!(by("Note 1").sound_state, SoundState::Pending);
        assert_eq!(by("Note 1").id.as_deref(), Some("customnote0"));
        assert_eq!(by("Note 2").frame, 1, "unparsable reads as 1");
        assert_eq!(by("Note 2").sound_state, SoundState::None);
        assert_eq!(by("Note 3").frame, 30, "a link past the end keeps its frame");
        assert_eq!(by("Startup note 1").frame, 0);
        assert_eq!(by("Shutdown note 1").frame, 20);
        assert_eq!(by("Note 5").frame, 0, "negative clamps to 0");
        assert_eq!(m.len(), 6);
    }

    #[test]
    fn ap_note_03_only_the_four_sound_actions_with_a_parameter_are_sound_markers() {
        for a in ["Sound", "2D Sound", "Vox", "Start looping sound"] {
            assert!(is_sound_action(a));
        }
        assert!(!is_sound_action("sound") && !is_sound_action("Play Fx"));
        assert!(is_stop_sound_action("Stop Sound") && is_stop_sound_action("Stop looping sound"));
        assert!(!is_stop_sound_action("Sound") && !is_sound_action("Stop Sound"));
        let f =
            fields(&[("customnote0action", "Sound"), ("customnote1action", "Vox"), ("customnote1actionparam1", "v")]);
        let m = read_gdt_notes(&f, &[], 10);
        assert_eq!(m[0].sound_state, SoundState::None);
        assert_eq!(m[1].sound_state, SoundState::Pending);
    }

    #[test]
    fn export_notes_clamp_to_the_clip() {
        let m = export_markers(&[("a".into(), -2), ("b".into(), 99)], 10);
        assert_eq!((m[0].frame, m[1].frame), (0, 10));
    }

    #[test]
    fn ap_note_34_actions_group_by_the_words_in_their_names() {
        let g = |a| group_of(a);
        assert_eq!(g("None"), None);
        assert_eq!(g("2D Sound"), Some("Sound"));
        assert_eq!(g("Vox"), Some("Sound"));
        assert_eq!(g("Play Fx"), Some("FX"));
        assert_eq!(g("Call Client Script Function"), Some("Script"));
        assert_eq!(g("Show Graphic Content Sound"), Some("Graphic content"));
        assert_eq!(g("Clip Drop"), Some("Clip"));
        assert_eq!(g("Offhand Fire"), Some("Weapon"));
        assert_eq!(g("Set FOV"), Some("Camera"));
        assert_eq!(g("Attach Model"), Some("Model"));
        assert_eq!(g("Notify"), Some("Notify"));
        assert_eq!(g("Something New"), Some("Other"));
    }

    #[test]
    fn ap_note_34_the_picker_lists_none_then_groups_and_filters_by_every_word() {
        let all: Vec<String> =
            ["Play Fx", "None", "Sound", "Clip Drop", "Vox", "Sound", "Mystery"].iter().map(|s| (*s).into()).collect();
        let g = grouped(&all, None);
        assert_eq!(
            g,
            vec![
                (None, vec!["None".to_owned()]),
                (Some("Sound"), vec!["Sound".to_owned(), "Vox".to_owned()]),
                (Some("FX"), vec!["Play Fx".to_owned()]),
                (Some("Clip"), vec!["Clip Drop".to_owned()]),
                (Some("Other"), vec!["Mystery".to_owned()]),
            ]
        );
        let f = grouped(&all, Some("sound"));
        assert_eq!(f, vec![(Some("Sound"), vec!["Sound".to_owned(), "Vox".to_owned()])]);
        assert_eq!(grouped(&all, Some("clip drop")), vec![(Some("Clip"), vec!["Clip Drop".to_owned()])]);
        assert!(grouped(&all, Some("zzz")).is_empty());
    }
}
