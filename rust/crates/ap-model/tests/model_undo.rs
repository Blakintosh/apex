//! Value edits, their undo and redo, and how they order against placement steps.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

mod model_support;

use ap_model::history::BatchId;
use ap_model::placement::Stepped;
use ap_model::store::EditOutcome;
use ap_model::store::ExtensionWrite;
use model_support::*;

fn file() -> String {
    gdt(&[
        root("base", "weapon", &[("damage", "30"), ("clip", "10")]),
        derived("kid", "base", &[("clip", "12")]),
        root("other", "weapon", &[("damage", "5")]),
    ]
    .concat())
}

#[test]
fn ap_undo_01_history_belongs_to_the_record() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let base = id(&store, "base");
    store.set_value(base, "damage", Some("31"), false, t(0));
    store.set_value(base, "clip", Some("11"), false, t(10));
    assert_eq!(store.record(base).history().undo_len(), 2);
    assert_eq!(store.change_count(base), 2);
    let u = store.undo_record(base, t(20)).unwrap();
    assert_eq!(u.changes[0].key, "clip");
    assert_eq!(store.value(base, "clip"), Some("10"));
    assert_eq!(store.change_count(base), 1);
    store.redo_record(base).unwrap();
    assert_eq!(store.value(base, "clip"), Some("11"));
}

#[test]
fn ap_undo_02_a_scrub_is_one_step() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let base = id(&store, "base");
    for (i, v) in ["31", "32", "33", "34"].iter().enumerate() {
        store.set_value(base, "damage", Some(v), true, t(i as u64 * 300));
    }
    assert_eq!(store.record(base).history().undo_len(), 1);
    store.undo_record(base, t(5000));
    assert_eq!(store.value(base, "damage"), Some("30"));
}

#[test]
fn ap_undo_04_a_multi_key_step_is_undone_newest_change_first() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let base = id(&store, "base");
    let writes = vec![
        ("damage".to_owned(), Some("1".to_owned())),
        ("damage".to_owned(), Some("2".to_owned())),
        ("clip".to_owned(), None),
    ];
    let changes = store.apply_step(base, &writes, None, t(0));
    assert_eq!(changes.len(), 3);
    assert_eq!(store.value(base, "clip"), None);
    store.undo_record(base, t(1));
    assert_eq!(store.value(base, "damage"), Some("30"));
    assert_eq!(store.value(base, "clip"), Some("10"));
}

#[test]
fn ap_undo_07_undo_all_is_one_step_back_to_the_baseline() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let base = id(&store, "base");
    store.set_value(base, "damage", Some("1"), false, t(0));
    store.set_value(base, "clip", None, false, t(1));
    store.set_value(base, "new", Some("x"), false, t(2));
    assert_eq!(store.undo_all(base, t(3)), 3);
    assert_eq!(store.change_count(base), 0);
    assert_eq!(store.value(base, "clip"), Some("10"));
    assert_eq!(store.value(base, "new"), None);
    // Ctrl+Z brings them all back.
    store.undo_record(base, t(4));
    assert_eq!(store.change_count(base), 3);
}

#[test]
fn ap_undo_08_a_batch_undoes_as_a_whole_while_it_is_each_records_newest() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let (a, b) = (id(&store, "base"), id(&store, "other"));
    let batch = BatchId(7);
    let w = vec![("damage".to_owned(), Some("99".to_owned()))];
    store.apply_step(a, &w, Some(batch), t(0));
    store.apply_step(b, &w, Some(batch), t(0));
    store.set_value(b, "clip", Some("1"), false, t(1));
    // b's newest step isn't the batch's any more: only a is undone.
    assert_eq!(store.undo_batch(&[a, b], batch, t(2)), vec![a]);
    assert_eq!(store.value(b, "damage"), Some("99"));
}

#[test]
fn ap_undo_08_a_batch_redoes_as_a_whole_while_it_is_each_records_newest_undone() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let (a, b) = (id(&store, "base"), id(&store, "other"));
    let batch = BatchId(3);
    store.set_value_in(a, "damage", Some("1"), false, Some(batch), t(0));
    store.set_value_in(b, "damage", Some("1"), false, Some(batch), t(0));
    assert_eq!(store.undo_batch(&[a, b], batch, t(1)), vec![a, b]);
    assert_eq!(store.redo_batch(&[a, b], batch), vec![a, b]);
    assert_eq!(store.value(a, "damage"), Some("1"));
    assert_eq!(store.value(b, "damage"), Some("1"));
    // Another step undone on top: the batch's isn't the newest undone, so it stays.
    store.undo_batch(&[a], batch, t(2));
    store.set_value(a, "clip", Some("2"), false, t(3));
    store.undo_record(a, t(4));
    assert!(store.redo_batch(&[a], batch).is_empty());
}

#[test]
fn ap_undo_19_a_table_cell_edit_carries_its_batch_and_a_scrub_in_it_coalesces() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let base = id(&store, "base");
    let cell = BatchId(11);
    for (i, v) in ["31", "32", "33"].iter().enumerate() {
        store.set_value_in(base, "damage", Some(v), true, Some(cell), t(i as u64 * 100));
    }
    let history = store.record(base).history();
    assert_eq!(history.undo_len(), 1);
    assert_eq!(history.next_undo().unwrap().batch, Some(cell));
    // A scrub of the same key made elsewhere (another batch, or none) doesn't join the table's step.
    store.set_value(base, "damage", Some("34"), true, t(400));
    assert_eq!(store.record(base).history().undo_len(), 2);
    store.undo_record(base, t(500));
    assert_eq!(store.undo_batch(&[base], cell, t(600)), vec![base]);
    assert_eq!(store.value(base, "damage"), Some("30"));
}

#[test]
fn ap_undo_10_discard_all_puts_values_back_and_forgets_history() {
    let (mut store, _, gdts) = session(&[("source_data/w.gdt", &file())]);
    let base = id(&store, "base");
    store.set_value(base, "damage", Some("1"), false, t(0));
    let made = store.create_asset("made", "weapon", gdts[0]).unwrap();
    store.copy_into(&[base], gdts[0], t(1));
    assert_eq!(store.discard_all(), 3);
    assert_eq!(store.value(base, "damage"), Some("30"));
    assert!(!store.record(base).history().can_undo());
    assert!(!store.record(made).is_live());
    assert!(store.find("base_copy").is_none());
    assert!(!store.placement().can_undo());
    assert_eq!(store.session_change_count(), 0);
}

#[test]
fn ap_undo_11_extension_edits_undo_into_the_block_of_wherever_the_asset_is_now() {
    let side = gdt(&block("base", "weapon-tech", &[("wtKick1", "1")]));
    let other = gdt(&root("x", "weapon", &[]));
    let (mut store, _, gdts) =
        session(&[("source_data/w.gdt", &file()), ("source_data/w.gdtx", &side), ("source_data/o.gdt", &other)]);
    let base = id(&store, "base");
    assert_eq!(store.extension_value(base, "weapon-tech", "wtkick1").as_deref(), Some("1"));
    let out =
        store.set_extension_value(base, ExtensionWrite::new("weapon-tech", "wtKick1", Some("2")), false, t(0)).unwrap();
    assert!(matches!(out, EditOutcome::Written { .. }));
    assert_eq!(store.change_count(base), 1);
    // Moved to another GDT: its blocks go with it, and undo writes there.
    store.move_into(&[base], gdts[1], t(1)).unwrap();
    assert_eq!(store.extension_value(base, "weapon-tech", "wtKick1").as_deref(), Some("2"));
    store.undo_record(base, t(2));
    assert_eq!(store.extension_value(base, "weapon-tech", "wtKick1").as_deref(), Some("1"));
}

#[test]
fn ap_undo_11_a_key_the_deffile_declares_is_refused_for_extension_data() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    store.set_schema(schema("weapon", &[("damage", "0")]));
    let base = id(&store, "base");
    let err = store
        .set_extension_value(base, ExtensionWrite::new("weapon-tech", "damage", Some("1")), false, t(0))
        .unwrap_err();
    assert_eq!(err, "damage is a weapon key: it belongs in the GDT, not in weapon-tech's data.");
}

#[test]
fn ap_undo_12_the_same_value_is_not_recorded() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let base = id(&store, "base");
    assert_eq!(store.set_value(base, "damage", Some("30"), false, t(0)), EditOutcome::Unchanged);
    assert!(!store.record(base).history().can_undo());
}

#[test]
fn ap_edt_30_a_derived_asset_back_at_its_inherited_value_inherits_again() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let kid = id(&store, "kid");
    // damage isn't kid's own: typing the inherited value stores nothing.
    store.set_value(kid, "damage", Some("31"), false, t(0));
    assert_eq!(store.value(kid, "damage"), Some("31"));
    let out = store.set_value(kid, "damage", Some("30"), false, t(1));
    assert_eq!(out, EditOutcome::Written { before: Some("31".into()), stored: None, recorded: true });
    assert_eq!(store.value(kid, "damage"), None);
    assert_eq!(store.change_count(kid), 0);
    // clip is its own: the same rule doesn't remove it.
    store.set_value(kid, "clip", Some("10"), false, t(2));
    assert_eq!(store.value(kid, "clip"), Some("10"));
}

#[test]
fn ap_undo_15_a_placement_step_is_taken_only_when_newer_than_the_active_value_step() {
    let (mut store, _, gdts) = session(&[("source_data/w.gdt", &file())]);
    let base = id(&store, "base");
    store.copy_into(&[id(&store, "other")], gdts[0], t(100));
    store.set_value(base, "damage", Some("1"), false, t(200));
    // The value edit is newer: Ctrl+Z on base undoes it first.
    assert!(matches!(store.undo(Some(base), false, t(300)), Stepped::Value(_)));
    assert!(matches!(store.undo(Some(base), false, t(400)), Stepped::Placement { .. }));
    assert!(store.find("other_copy").is_none());
    // Redo: the placement undo (t=400) is newer than base's last undo (t=300).
    match store.redo(Some(base), false, t(500)) {
        Stepped::Placement { text, .. } => assert_eq!(text, "Copied other into w as other_copy"),
        other => panic!("{other:?}"),
    }
    assert!(store.find("other_copy").is_some());
    assert!(matches!(store.redo(Some(base), false, t(600)), Stepped::Value(_)));
    assert_eq!(store.value(base, "damage"), Some("1"));
}

#[test]
fn ap_undo_fix_every_value_edit_clears_placement_redo() {
    let (mut store, _, gdts) = session(&[("source_data/w.gdt", &file())]);
    let base = id(&store, "base");
    let other = id(&store, "other");
    for edit in 0..3 {
        store.copy_into(&[other], gdts[0], t(0));
        store.undo(None, false, t(1));
        assert!(store.placement().can_redo());
        match edit {
            // compare's ◀ and deffile buttons
            0 => {
                store.apply_step(base, &[("damage".into(), Some(format!("{edit}x")))], None, t(2));
            }
            // Undo all
            1 => {
                store.undo_all(base, t(2));
            }
            // a table's bulk apply
            _ => {
                store.apply_step(base, &[("clip".into(), Some("77".into()))], Some(BatchId(1)), t(2));
            }
        }
        assert!(!store.placement().can_redo(), "edit path {edit} left placement redo");
    }
}

#[test]
fn ap_brw_43_placement_undo_waits_for_a_running_save() {
    let (mut store, _, gdts) = session(&[("source_data/w.gdt", &file())]);
    store.copy_into(&[id(&store, "other")], gdts[0], t(0));
    assert!(matches!(store.undo(None, true, t(1)), Stepped::Blocked));
    assert!(store.find("other_copy").is_some());
    assert_eq!(ap_model::placement::WAIT_FOR_SAVE, "Wait for the save to finish, then try again.");
}

#[test]
fn ap_undo_fix_history_cap_holds_through_the_store() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let base = id(&store, "base");
    for i in 0..1100u64 {
        store.set_value(base, "damage", Some(&i.to_string()), false, t(i * 2000));
    }
    assert_eq!(store.record(base).history().undo_len(), ap_model::history::MAX_STEPS);
}

#[test]
fn ap_undo_10_discard_all_drops_sidecar_edits() {
    let side = gdt(&block("base", "weapon-tech", &[("wtKick1", "1")]));
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file()), ("source_data/w.gdtx", &side)]);
    let base = id(&store, "base");
    store.set_extension_value(base, ExtensionWrite::new("weapon-tech", "wtKick1", Some("2")), false, t(0)).unwrap();
    store.set_extension_value(base, ExtensionWrite::new("weapon-tech", "wtKick2", Some("9")), false, t(1)).unwrap();
    assert_eq!(store.change_count(base), 2);
    assert!(store.discard_all() >= 2);
    assert_eq!(store.extension_value(base, "weapon-tech", "wtKick1").as_deref(), Some("1"));
    assert_eq!(store.extension_value(base, "weapon-tech", "wtKick2"), None);
    assert_eq!(store.change_count(base), 0);
    assert!(!store.record(base).history().can_undo());
}

#[test]
fn ap_undo_12_a_key_written_as_its_unowned_default_is_written_but_not_recorded() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    store.set_schema(schema("weapon", &[("spread", "0")]));
    let base = id(&store, "base");
    let out = store.set_value(base, "spread", Some("0"), false, t(0));
    assert_eq!(out, EditOutcome::Written { before: None, stored: Some("0".into()), recorded: false });
    assert!(!store.record(base).history().can_undo());
}

#[test]
fn ap_undo_18_compare_steps_the_base_record_even_with_a_newer_placement_step() {
    let (mut store, _, gdts) = session(&[("source_data/w.gdt", &file())]);
    let base = id(&store, "base");
    store.set_value(base, "damage", Some("31"), false, t(0));
    store.copy_into(&[base], gdts[0], t(5));
    let u = store.undo_record(base, t(6)).unwrap();
    assert_eq!(u.changes.len(), 1);
    assert_eq!(store.value(base, "damage"), Some("30"));
    // The placement step is untouched: compare's Ctrl+Z never takes it.
    assert!(store.placement().can_undo());
    assert!(store.redo_record(base).is_some());
    assert_eq!(store.value(base, "damage"), Some("31"));
}

#[test]
fn ap_undo_20_a_partly_failed_button_is_one_step() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let base = id(&store, "base");
    let writes = vec![("damage".to_owned(), Some("1".to_owned())), ("clip".to_owned(), Some("2".to_owned()))];
    assert_eq!(store.apply_step(base, &writes, None, t(0)).len(), 2);
    assert_eq!(store.record(base).history().undo_len(), 1);
    store.undo_record(base, t(1));
    assert_eq!((store.value(base, "damage"), store.value(base, "clip")), (Some("30"), Some("10")));
}

#[test]
fn issue_1_remove_all_overrides_makes_a_derived_asset_inherit_everything_as_one_step() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let (kid, base) = (id(&store, "kid"), id(&store, "base"));
    assert_eq!(store.remove_overrides(kid, t(0)), 1);
    assert_eq!(store.effective_values(kid).get("clip").map(String::as_str), Some("10"), "the parent's clip again");
    assert_eq!(store.remove_overrides(base, t(1)), 0, "a root asset has nothing to give up");
    store.undo_record(kid, t(2)).unwrap();
    assert_eq!(store.effective_values(kid).get("clip").map(String::as_str), Some("12"));
}

#[test]
fn issue_1_reset_to_defaults_writes_the_deffile_defaults_that_differ_as_one_step() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    store.set_schema(schema("weapon", &[("damage", "25"), ("clip", "10")]));
    let base = id(&store, "base");
    assert_eq!(store.reset_to_defaults(base, t(0)), 1, "damage 30 → 25; clip is already 10");
    assert_eq!(store.value(base, "damage"), Some("25"));
    store.undo_record(base, t(1)).unwrap();
    assert_eq!(store.value(base, "damage"), Some("30"));
}
