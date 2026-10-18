use super::*;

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
fn ap_note_05_rows_list_every_note_by_frame_then_lane_and_keep_their_place() {
    let mut rows = Rows::default();
    let markers = vec![gdt("sound_customnote0", 4, "Sound", Some("a")), export("sndnt#fire", 4), gdt("customnote0", 4, "Sound", Some("b")), gdt("fx_customnote0", 1, "Play Fx", None)];
    assert!(rows.sync(&markers));
    assert_eq!(rows.order, ["fx_customnote0", "customnote0", "export:sndnt#fire@4", "sound_customnote0"]);
    // An edit that keeps the set rebuilds nothing: the order holds even when a frame moves.
    let mut moved = markers.clone();
    moved[2].frame = 9;
    assert!(!rows.sync(&moved));
    assert_eq!(rows.order[1], "customnote0");
    assert_eq!(rows.get("customnote0").unwrap().marker.frame, 9);
    // A new note is spliced in where its frame puts it; the others stay.
    let mut added = moved.clone();
    added.push(gdt("customnote1", 2, "Sound", None));
    assert!(rows.sync(&added));
    assert_eq!(rows.order, ["fx_customnote0", "customnote1", "customnote0", "export:sndnt#fire@4", "sound_customnote0"]);
    // Removed: its row goes, nothing else moves.
    added.retain(|m| m.id.as_deref() != Some("fx_customnote0"));
    rows.sync(&added);
    assert_eq!(rows.order, ["customnote1", "customnote0", "export:sndnt#fire@4", "sound_customnote0"]);
}

#[test]
fn ap_note_05_a_repeated_export_on_one_frame_gets_its_own_row() {
    let mut rows = Rows::default();
    rows.sync(&[export("fire", 3), export("fire", 3)]);
    assert_eq!(rows.order, ["export:fire@3", "export:fire@3#2"]);
}

#[test]
fn ap_note_06_lanes_follow_the_id_and_from_anim_shows_only_with_exports() {
    assert_eq!(lane_of("fx_startupnote2"), Lane::Fx);
    assert_eq!(lane_of("sound_customnote1"), Lane::Sound);
    assert_eq!(lane_of("shutdownnote0"), Lane::Notes);
    assert_eq!(lanes(false), [Lane::Notes, Lane::Fx, Lane::Sound]);
    assert_eq!(lanes(true), [Lane::Notes, Lane::FromAnim, Lane::Fx, Lane::Sound]);
}

#[test]
fn ap_note_07_the_count_and_its_tip() {
    let mut rows = Rows::default();
    rows.sync(&[gdt("customnote0", 1, "Sound", None), export("a", 2), export("b", 3)]);
    assert_eq!(rows.count(), ("3".into(), "1 note in the GDT entry, 2 notes exported in the xanim".into()));
    assert_eq!(Rows::default().count(), (String::new(), "0 notes in the GDT entry, 0 notes exported in the xanim".into()));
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
    assert!(add_tip(0.0).starts_with("Add a sound note at frame 1, the first"));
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
        assert_eq!(rows.count().0, (n + 2).to_string(), "the header counts the new note with the export");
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
fn a_chips_kind_follows_its_action_and_the_xanims_own_notes_are_from_anim() {
    assert_eq!(NoteKind::of_action(Some("Sound")), NoteKind::Sound);
    assert_eq!(NoteKind::of_action(Some("Rumble")), NoteKind::Rumble);
    assert_eq!(NoteKind::of_action(Some("Self Notify")), NoteKind::Notify);
    assert_eq!(NoteKind::of_action(Some("Play Fx")), NoteKind::Notify);
    assert_eq!(NoteKind::of_action(None), NoteKind::Notify);
    let mut rows = Rows::default();
    rows.sync(&[gdt("customnote0", 4, "Rumble", Some("a")), export("sndnt#fire", 4)]);
    assert_eq!(rows.get("customnote0").unwrap().kind(), NoteKind::Rumble);
    assert_eq!(rows.get("export:sndnt#fire@4").unwrap().kind(), NoteKind::FromAnim);
}

#[test]
fn a_parameter_named_for_a_bone_or_tag_takes_the_bone_column() {
    assert!(is_bone_param("Tag"));
    assert!(is_bone_param("Bone name"));
    assert!(is_bone_param("FX tag"));
    assert!(!is_bone_param("Parameter 2"));
    assert!(!is_bone_param("Stage"));
}
