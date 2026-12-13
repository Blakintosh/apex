use super::*;

#[test]
fn boundary_slots_fall_back_to_the_matching_sound_category() {
    let general_full = |key: &str| if key.starts_with("sound_") { String::new() } else { "Sound".into() };
    assert_eq!(boundary_slot(true, &general_full).as_deref(), Some("sound_startupnote0"));
    assert_eq!(boundary_slot(false, &general_full).as_deref(), Some("sound_shutdownnote0"));
    assert_eq!(boundary_slot(false, &|_| "Sound".into()), None);
}

#[test]
fn recent_actions_are_unique_legal_for_the_slot_and_leave_search_alone() {
    let mut recent = RecentActions::default();
    for a in ["Sound", "Vox", "Rumble", "Sound", "None"] {
        recent.remember(a);
    }
    let actions = vec!["Sound".into(), "Rumble".into(), "None".into()];
    let groups = recent.groups(&actions, None);
    assert_eq!(groups.first(), Some(&(Some("Recent"), vec!["Sound".into(), "Rumble".into()])));
    assert_eq!(groups.iter().map(|(_, names)| names.len()).sum::<usize>(), 3);
    assert_eq!(recent.groups(&actions, Some("sound")), notes::grouped(&actions, Some("sound")));
}

fn gdt(id: &str, frame: i32, action: &str, param: Option<&str>) -> NotetrackMarker {
    let mut m = NotetrackMarker::new(frame, format!("Note {id}"), NotetrackSource::Gdt);
    m.id = Some(id.to_owned());
    m.action = Some(action.to_owned());
    m.param = param.map(str::to_owned);
    m
}

fn export(label: &str, frame: i32) -> NotetrackMarker {
    NotetrackMarker::new(frame, label, NotetrackSource::Export)
}

#[test]
fn ap_note_05_rows_are_chronological_actions_before_cues_and_keep_their_slot() {
    let mut rows = Rows::default();
    let markers = vec![gdt("sound_customnote0", 4, "Sound", Some("a")), export("sndnt#fire", 4), gdt("customnote0", 4, "Sound", Some("b")), gdt("fx_customnote0", 1, "Play Fx", None)];
    assert!(rows.sync(&markers));
    assert_eq!(rows.order, ["fx_customnote0", "customnote0", "sound_customnote0", "export:sndnt#fire@4"]);
    // A retime reorders the list after it is written; the row (and so the selection) stays with its slot.
    let mut moved = markers.clone();
    moved[2].frame = 9;
    assert!(rows.sync(&moved));
    assert_eq!(rows.order, ["fx_customnote0", "sound_customnote0", "export:sndnt#fire@4", "customnote0"]);
    assert_eq!(rows.get("customnote0").unwrap().marker.frame, 9);
    // The same notes again: nothing changes.
    assert!(!rows.sync(&moved));
    // Slots sort by number, not text: customnote2 before customnote10.
    let mut r = Rows::default();
    r.sync(&[gdt("customnote10", 3, "Sound", None), gdt("customnote2", 3, "Sound", None)]);
    assert_eq!(r.order, ["customnote2", "customnote10"]);
    // Removed: its row goes.
    moved.retain(|m| m.id.as_deref() != Some("fx_customnote0"));
    rows.sync(&moved);
    assert_eq!(rows.order, ["sound_customnote0", "export:sndnt#fire@4", "customnote0"]);
}

/// The proposal's reload clip: six actions (three at 23, two at 44, one at 47) and six exported cues.
fn reload() -> Rows {
    let mut rows = Rows::default();
    let mut m = vec![
        gdt("customnote0", 23, "Sound", Some("fly_an94_mag_out")),
        gdt("customnote1", 23, "Sound", Some("clip_out")),
        gdt("customnote2", 23, "Rumble", Some("reload_large")),
        gdt("customnote3", 44, "Sound", Some("fly_an94_mag_in")),
        gdt("customnote4", 44, "Sound", Some("clip_in")),
        gdt("customnote5", 47, "Rumble", Some("reload_large")),
    ];
    for (i, f) in [23, 23, 44, 44, 47, 60].into_iter().enumerate() {
        m.push(export(&format!("cue{i}"), f));
    }
    rows.sync(&m);
    rows
}

#[test]
fn ap_note_07_actions_and_cues_count_apart() {
    let rows = reload();
    assert_eq!(rows.counts(), Counts { actions: 6, cues: 6, problems: 0 });
}

#[test]
fn ap_note_08_cues_collapse_while_there_are_actions_and_show_for_an_export_only_clip() {
    let rows = reload();
    let f = Filter::default();
    let shown = f.shown(&rows);
    assert_eq!(shown.len(), 6);
    assert!(shown.iter().all(|k| !k.starts_with("export:")));
    let mut only = Rows::default();
    only.sync(&[export("a", 1), export("b", 2)]);
    assert_eq!(f.shown(&only).len(), 2, "an export-only clip lists its cues");
    let all = Filter { cues: Some(true), ..Filter::default() };
    assert_eq!(all.shown(&rows).len(), 12);
    let none = Filter { actions: false, cues: Some(true), ..Filter::default() };
    assert_eq!(none.shown(&rows).len(), 6);
    assert!(none.is_narrowed() && !f.is_narrowed());
}

#[test]
fn ap_note_08_the_filter_matches_family_alias_and_slot_across_prefixes() {
    let mut rows = reload();
    let q = |s: &str| Filter { query: s.into(), cues: Some(true), ..Filter::default() };
    assert_eq!(q("rumble").shown(&rows), ["customnote2", "customnote5"]);
    assert_eq!(q("weapon").shown(&rows), ["customnote2", "customnote5"], "Rumble is in the Weapon family");
    assert_eq!(q("mag").shown(&rows), ["customnote0", "customnote3"]);
    assert_eq!(q("customnote4").shown(&rows), ["customnote4"]);
    assert_eq!(q("clip in").shown(&rows), ["customnote4"], "every word must match");
    assert_eq!(q("cue5").shown(&rows), ["export:cue5@60"]);
    rows.by_key.get_mut("customnote1").unwrap().problem = Some("Bad".into());
    let problems = Filter { problems: true, cues: Some(true), ..Filter::default() };
    assert_eq!(problems.shown(&rows), ["customnote1"], "only actions with a problem; cues have none");
    assert_eq!(rows.counts().problems, 1);
}

#[test]
fn ap_note_15_add_falls_back_to_a_sound_slot_and_says_why_when_full() {
    let general_full = |k: &str| if k.starts_with("customnote") { "Sound".to_owned() } else { String::new() };
    assert_eq!(add_slot(&general_full).as_deref(), Ok("sound_customnote0"));
    let full = |_: &str| "Sound".to_owned();
    assert!(add_slot(&full).unwrap_err().contains("50 notes and 20 sound notes"));
    assert_eq!(free_slot("startupnote", &|_| String::new()).as_deref(), Some("startupnote0"));
    let w = add_boundary("startupnote0", true);
    assert_eq!(w.values[0], ("startupnote0action".to_owned(), "Sound".to_owned()));
    assert!(w.values.iter().all(|(k, _)| !k.ends_with("frame")), "a boundary action has no frame of its own");
}

#[test]
fn ap_note_16_duplicate_copies_the_action_onto_its_own_frame() {
    let w = duplicate("customnote7", "Sound", "clip_out", "", 30, "Sound · clip_out");
    assert_eq!(
        w.values,
        [
            ("customnote7action".to_owned(), "Sound".to_owned()),
            ("customnote7frame".to_owned(), "30".to_owned()),
            ("customnote7actionparam1".to_owned(), "clip_out".to_owned()),
            ("customnote7actionparam2".to_owned(), String::new()),
            ("customnote7useexistingnote".to_owned(), String::new()),
        ]
    );
    assert_eq!(w.description, "Duplicated Sound · clip_out at frame 30");
    assert_eq!(duplicate("customnote7", "Sound", "", "", 0, "x").values[1].1, "1", "never before frame 1");
}

#[test]
fn ap_note_20_detach_keeps_the_effective_frame_in_one_step() {
    let row = NoteRow { key: "customnote0".into(), marker: gdt("customnote0", 44, "Sound", Some("clip_in")), lane: Lane::Notes, problem: None };
    let w = detach(&row).unwrap();
    assert_eq!(w.values, [("customnote0useexistingnote".to_owned(), String::new()), ("customnote0frame".to_owned(), "44".to_owned())]);
    assert_eq!(w.description, "Detached Sound · clip_in at frame 44");
    let cue = NoteRow { key: "export:a@1".into(), marker: export("a", 1), lane: Lane::FromAnim, problem: None };
    assert_eq!(detach(&cue), None);
}

#[test]
fn ap_note_20_a_missing_or_ambiguous_link_is_a_problem() {
    let exports = [("clip_in".to_owned(), 44), ("fire".to_owned(), 3), ("fire".to_owned(), 9), ("dup".to_owned(), 5), ("DUP".to_owned(), 5)];
    assert_eq!(link_problem("clip_in", &exports), None);
    assert_eq!(link_problem("CLIP_IN", &exports), None, "names match as the game does, ignoring case");
    assert_eq!(link_problem("dup", &exports), None, "two of one name on one frame agree");
    assert!(link_problem("gone", &exports).unwrap().contains("doesn't export"));
    assert!(link_problem("fire", &exports).unwrap().contains("frames 3, 9"));
}

#[test]
fn ap_note_09_the_readout_says_the_last_frame_and_the_tip_the_count() {
    assert_eq!(readout(23.4, 79), "F23 / 79");
    assert_eq!(readout(0., 0), "F\u{2014}");
    assert!(readout_tip(79, "0.77 s / 2.63 s · 30 fps").starts_with("80 frames"));
    let past = NoteRow { key: "customnote0".into(), marker: gdt("customnote0", 84, "Sound", None), lane: Lane::Notes, problem: None };
    assert_eq!(frame_cell_text(&past, false, 79), "84 > 79");
    assert_eq!(frame_cell_text(&past, false, 0), "84");
    assert_eq!(source_text(&past, false), "GDT");
    assert_eq!(source_text(&past, true), "Linked");
}

#[test]
fn ap_note_05_a_repeated_export_on_one_frame_gets_its_own_row() {
    let mut rows = Rows::default();
    rows.sync(&[export("fire", 3), export("fire", 3)]);
    assert_eq!(rows.order, ["export:fire@3", "export:fire@3#2"]);
}

#[test]
fn ap_note_06_slot_families_follow_the_id() {
    assert_eq!(lane_of("fx_startupnote2"), Lane::Fx);
    assert_eq!(lane_of("sound_customnote1"), Lane::Sound);
    assert_eq!(lane_of("shutdownnote0"), Lane::Notes);
}

#[test]
fn ap_note_09_frame_text_for_ends_links_and_exports() {
    let row = |m: NotetrackMarker, lane| NoteRow { key: String::new(), marker: m, lane, problem: None };
    assert_eq!(row(gdt("startupnote0", 0, "Sound", None), Lane::Notes).frame_text(false), "Start");
    assert_eq!(row(gdt("fx_shutdownnote1", 30, "Sound", None), Lane::Fx).frame_text(false), "End");
    assert_eq!(row(gdt("customnote3", 12, "Sound", None), Lane::Notes).frame_text(true), "↪ 12");
    assert_eq!(row(export("fire", 7), Lane::FromAnim).frame_text(false), "7");
}

#[test]
fn ap_note_11_exported_notes_read_their_kind_and_parameter() {
    let row = |label: &str| NoteRow { key: String::new(), marker: export(label, 1), lane: Lane::FromAnim, problem: None };
    assert_eq!((row("sndnt#wpn_fire").export_action(), row("sndnt#wpn_fire").export_param()), ("Sound".into(), "wpn_fire".into()));
    assert_eq!(row("RMBNT#heavy").export_action(), "Rumble");
    assert_eq!((row("fx#muzzle").export_action(), row("fx#muzzle").export_param()), ("fx#".into(), "muzzle".into()));
    assert_eq!((row("end").export_action(), row("end").export_param()), ("end".into(), String::new()));
}

#[test]
fn ap_note_12_a_field_problem_wins_then_a_frame_past_the_end() {
    let row = NoteRow { key: "customnote0".into(), marker: gdt("customnote0", 40, "Sound", None), lane: Lane::Notes, problem: None };
    assert_eq!(problem_of(None, &row, 30).as_deref(), Some("Frame 40 is past the anim's last frame (30)"));
    assert_eq!(problem_of(Some("Bad".into()), &row, 30).as_deref(), Some("Bad"));
    assert_eq!(problem_of(None, &row, 0), None);
    assert_eq!(problem_of(None, &row, 40), None);
}

#[test]
fn ap_note_15_add_takes_the_next_free_custom_slot_at_the_playhead() {
    let used = |key: &str| if key == "customnote0action" { "Sound".to_owned() } else if key == "customnote1action" { "None".to_owned() } else { String::new() };
    assert_eq!(free_id(Lane::Notes, &used).as_deref(), Some("customnote1"));
    assert_eq!(free_id(Lane::Fx, &used).as_deref(), Some("fx_customnote0"));
    assert_eq!(free_id(Lane::FromAnim, &used), None);
    let full = |_: &str| "Sound".to_owned();
    assert_eq!(free_id(Lane::Notes, &full), None);
    assert_eq!(add_frame(0.2), 1);
    assert_eq!(add_frame(11.6), 12);
    let w = add("customnote1", Lane::Notes, 12);
    assert_eq!(w.description, "Added a Sound note at frame 12");
    assert_eq!(w.values[0], ("customnote1action".into(), "Sound".into()));
    assert_eq!(w.values[1], ("customnote1frame".into(), "12".into()));
    assert!(add_tip(0.0).starts_with("Add a sound note at frame 1"));
    assert!(add_tip(0.0).contains("Add start action"));
    assert!(add_tip(12.0).contains("frame 12 (Insert)"));
}

#[test]
fn ap_note_16_a_lane_add_clamps_and_fx_plays_an_effect() {
    let w = add("fx_customnote0", Lane::Fx, 20_000);
    assert_eq!(w.values[0].1, "Play Fx");
    assert_eq!(w.values[1].1, "10000");
    assert_eq!(add("customnote0", Lane::Sound, -3).values[1].1, "1");
}

#[test]
fn ap_note_17_remove_sets_none_and_exports_cannot_be_removed() {
    let row = NoteRow { key: "customnote2".into(), marker: gdt("customnote2", 3, "Sound", Some("wpn_fire")), lane: Lane::Notes, problem: None };
    let w = remove(&row).unwrap();
    assert_eq!(w.values, [("customnote2action".to_owned(), "None".to_owned())]);
    assert_eq!(w.description, "Removed Sound · wpn_fire");
    let ex = NoteRow { key: "export:a@1".into(), marker: export("a", 1), lane: Lane::FromAnim, problem: None };
    assert_eq!(remove(&ex), None);
}

#[test]
fn ap_note_19_add_as_note_borrows_the_export() {
    let ex = NoteRow { key: "export:sndnt#wpn_raise@0".into(), marker: export("sndnt#wpn_raise", 0), lane: Lane::FromAnim, problem: None };
    let w = add_from_export("customnote4", &ex);
    assert_eq!(w.description, "Added sndnt#wpn_raise as a note");
    assert_eq!(
        w.values,
        [
            ("customnote4action".to_owned(), "Sound".to_owned()),
            ("customnote4frame".to_owned(), "1".to_owned()),
            ("customnote4actionparam1".to_owned(), "wpn_raise".to_owned()),
            ("customnote4actionparam2".to_owned(), String::new()),
            ("customnote4useexistingnote".to_owned(), "sndnt#wpn_raise".to_owned()),
        ]
    );
    let other = NoteRow { marker: export("reload_start", 9), ..ex };
    assert_eq!(add_from_export("customnote4", &other).values[0].1, "Sound");
}

#[test]
fn ap_note_20_linking_and_unlinking_are_one_step_each() {
    let row = NoteRow { key: "customnote0".into(), marker: gdt("customnote0", 3, "Show Weapon", None), lane: Lane::Notes, problem: None };
    let w = link(&row, Some("fire")).unwrap();
    assert_eq!(w.values, [("customnote0useexistingnote".to_owned(), "fire".to_owned())]);
    assert_eq!(w.description, "Show Weapon on fire's frame");
    assert_eq!(link(&row, None).unwrap().description, "Show Weapon on its own frame");
    let start = NoteRow { key: "startupnote0".into(), marker: gdt("startupnote0", 0, "Sound", None), ..row };
    assert_eq!(link(&start, None), None);
}

#[test]
fn ap_note_28_neighbours_follow_playing_order_and_nudges_clamp() {
    let mut rows = Rows::default();
    rows.sync(&[gdt("customnote0", 2, "Sound", None), export("a", 5), gdt("fx_customnote0", 5, "Play Fx", None)]);
    assert_eq!(rows.neighbour(Some("customnote0"), 0., 1).as_deref(), Some("export:a@5"));
    assert_eq!(rows.neighbour(Some("export:a@5"), 0., 1).as_deref(), Some("fx_customnote0"));
    assert_eq!(rows.neighbour(Some("customnote0"), 0., -1), None);
    // None selected: from the playhead.
    assert_eq!(rows.neighbour(None, 2., 1).as_deref(), Some("export:a@5"));
    assert_eq!(rows.neighbour(None, 2., -1), None);
    assert_eq!(rows.neighbour(None, 6., -1).as_deref(), Some("fx_customnote0"));
    assert_eq!(nudged(1, -1, 30), 1);
    assert_eq!(nudged(30, 1, 30), 30);
    assert_eq!(nudged(40, 1, 30), 40);
    assert_eq!(nudged(5, 1, 0), 6);
}

#[test]
fn ap_note_32_a_property_key_finds_its_note() {
    let mut rows = Rows::default();
    rows.sync(&[gdt("customnote1", 2, "Sound", None), gdt("customnote12", 3, "Sound", None)]);
    assert_eq!(rows.row_for_property("customnote1actionparam1").as_deref(), Some("customnote1"));
    assert_eq!(rows.row_for_property("customnote12frame").as_deref(), Some("customnote12"));
    assert_eq!(rows.row_for_property("customnote3action"), None);
}

#[test]
fn ap_note_29_the_tip_adds_the_problem() {
    let row = NoteRow { key: "customnote0".into(), marker: gdt("customnote0", 3, "Sound", Some("x")), lane: Lane::Notes, problem: Some("Bad".into()) };
    assert!(row.tip().ends_with("\n⚠ Bad"));
    assert!(row.tip().starts_with("Sound · x  ·  frame 3"));
}

/// Three adds, as + Add note, a double-click or Insert make them: each its own slot and undo step, and each listed at
/// once, even while the preview's markers still show the entry as it was before them (they once listed one row).
#[test]
fn ap_note_15_fix_three_adds_give_three_rows_three_steps_and_three_slots() {
    use ap_model::record::Timestamp;

    use crate::test_assets::{id, root, store};

    let mut s = store(&[root("vm_idle", "xanim", &[])], &[]);
    let anim = id(&s, "vm_idle");
    let stale = vec![export("clip_out", 20)];
    let exported = [("clip_out".to_owned(), 20)];
    let mut rows = Rows::default();
    let mut slots = Vec::new();
    for (n, frame) in [1, 12, 30].into_iter().enumerate() {
        let slot = free_id(Lane::Notes, &|k| s.value(anim, k).unwrap_or_default().to_owned()).unwrap();
        let w = add(&slot, Lane::Notes, frame);
        let values: Vec<(String, Option<String>)> = w.values.into_iter().map(|(k, v)| (k, Some(v))).collect();
        s.apply_step(anim, &values, None, Timestamp(n as u64));
        slots.push(slot);
        let fields: HashMap<String, String> = s.effective_values(anim).iter().map(|(k, v)| (k.to_owned(), v.clone())).collect();
        let clip = Clip { markers: &stale, export_notes: &exported, last_frame: 40 };
        rows.sync(&current_markers(&fields, Some(clip)));
        assert_eq!(rows.counts(), Counts { actions: n + 1, cues: 1, problems: 0 }, "the new action is counted with the cue");
    }
    assert_eq!(slots, ["customnote0", "customnote1", "customnote2"]);
    assert_eq!(rows.iter().filter(|r| !r.is_read_only()).map(|r| r.key.as_str()).collect::<Vec<_>>(), slots);
    assert_eq!(s.record(anim).history().undo_len(), 3);
    // With no clip the entry alone is read.
    let fields: HashMap<String, String> = s.effective_values(anim).iter().map(|(k, v)| (k.to_owned(), v.clone())).collect();
    assert_eq!(current_markers(&fields, None).len(), 3);
}

#[test]
fn ap_note_05_a_shown_marker_is_kept_only_while_it_matches_the_entry() {
    let mut shown = gdt("customnote0", 5, "Sound", Some("a"));
    shown.label = "resolved".into();
    let fields: HashMap<String, String> =
        [("customnote0action", "Sound"), ("customnote0actionparam1", "a"), ("customnote0frame", "5")].into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
    let markers = [shown.clone()];
    let clip = Clip { markers: &markers, export_notes: &[], last_frame: 40 };
    assert_eq!(current_markers(&fields, Some(clip))[0].label, "resolved");
    let mut moved = fields.clone();
    moved.insert("customnote0frame".into(), "9".into());
    let fresh = current_markers(&moved, Some(clip));
    assert_eq!((fresh[0].frame, fresh[0].label.as_str()), (9, "Note 1"));
}

#[test]
fn ap_note_10_params_show_where_the_rules_show_them_and_both_when_no_rules_ran() {
    assert!(uses_param(Some(false), true));
    assert!(!uses_param(Some(true), true));
    assert!(uses_param(Some(true), false), "no deffile ran: both show");
    assert!(!uses_param(None, false), "a note without the parameter shows none");
}

#[test]
fn ap_note_13_a_note_whose_action_was_empty_or_none_is_added() {
    assert!(is_added(Some("")));
    assert!(is_added(Some(" None ")));
    assert!(!is_added(Some("Play Fx")));
    assert!(!is_added(None));
}

#[test]
fn a_parameter_named_for_a_bone_or_tag_takes_the_bone_column() {
    assert!(is_bone_param("Tag"));
    assert!(is_bone_param("Bone name"));
    assert!(is_bone_param("FX tag"));
    assert!(!is_bone_param("Parameter 2"));
    assert!(!is_bone_param("Stage"));
}
