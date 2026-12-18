//! A journal putting last session back: the model's replay entry points (AP-SAVE-29, AP-SESS-09, AP-UNDO-21).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

mod model_support;

use ap_model::record::Values;
use ap_model::store::JournalChange;
use model_support::*;

fn file() -> String {
    gdt(&[root("gun", "weapon", &[("damage", "30")]), derived("kid", "gun", &[])].concat())
}

fn change(key: &str, old: Option<&str>, new: Option<&str>) -> JournalChange {
    JournalChange { key: key.into(), old: old.map(Into::into), new: new.map(Into::into) }
}

#[test]
fn ap_undo_21_replayed_edits_record_no_history() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let gun = id(&store, "gun");
    let conflicts = store.restore_values(gun, &[change("damage", Some("30"), Some("45"))], false);
    assert!(conflicts.is_empty());
    assert_eq!(store.value(gun, "damage"), Some("45"));
    assert_eq!(store.change_count(gun), 1);
    assert!(!store.record(gun).history().can_undo());
}

#[test]
fn ap_sess_09_the_users_value_wins_and_a_gdt_change_since_is_reported() {
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file())]);
    let gun = id(&store, "gun");
    // The user changed 25 → 45; the GDT holds 30 now.
    let conflicts =
        store.restore_values(gun, &[change("damage", Some("25"), Some("45")), change("new", None, Some(""))], false);
    assert_eq!(conflicts, vec!["gun · damage: yours 45, GDT now 30, was 25"]);
    assert_eq!(store.value(gun, "damage"), Some("45"));
    assert_eq!(store.value(gun, "new"), Some(""));
}

#[test]
fn ap_save_29_structural_ops_replay_in_order() {
    let other = gdt(&root("x", "weapon", &[]));
    let (mut store, _, g) = session(&[("source_data/w.gdt", &file()), ("source_data/o.gdt", &other)]);
    let fresh = store.replay_new_gdt("source_data/fresh.gdt");
    assert_eq!(store.replay_new_gdt("source_data/fresh.gdt"), fresh);
    let values: Values = [("damage", "1".to_owned())].into_iter().collect();
    let made = store.replay_add("source_data/fresh.gdt", "made", "weapon", None, None, values, None).unwrap();
    assert_eq!(store.record(made).gdt(), fresh);
    assert_eq!(store.change_count(made), 0);
    assert!(store.replay_add("source_data/nope.gdt", "x2", "weapon", None, None, Values::new(), None).is_none());
    assert!(store.replay_add("source_data/fresh.gdt", "gun", "weapon", None, None, Values::new(), None).is_none());

    let gun = store.replay_rename("source_data/w.gdt", "gun", "rifle").unwrap();
    assert_eq!(store.record(id(&store, "kid")).parent(), Some("rifle"));
    store.replay_move_entry("source_data/w.gdt", "rifle", "source_data/o.gdt", "weapon", None, None, None).unwrap();
    assert_eq!(store.record(gun).gdt(), g[1]);
    // The old file was saved without it and the new one wasn't: the entry's values bring it back.
    let back: Values = [("k", "v".to_owned())].into_iter().collect();
    let ghost = store
        .replay_move_entry("source_data/w.gdt", "gone", "source_data/o.gdt", "weapon", None, Some(back), None)
        .unwrap();
    assert_eq!(store.value(ghost, "k"), Some("v"));
    let flat: Values = [("damage", "30".to_owned())].into_iter().collect();
    let kid = store.replay_underive("source_data/w.gdt", "kid", flat).unwrap();
    assert_eq!(store.record(kid).parent(), None);
    assert_eq!(store.replay_delete("source_data/w.gdt", "kid"), Some(kid));
    assert_eq!(store.replay_delete("source_data/w.gdt", "kid"), None);
    assert_eq!(
        store.ops().iter().map(|o| o.name()).collect::<Vec<_>>(),
        vec!["gdt", "add", "ren", "mov", "mov", "flat", "del"]
    );
    assert!(!store.placement().can_undo(), "a replay pushes no placement step");
}

#[test]
fn ap_sess_09_extension_values_come_back_into_their_block() {
    let side = gdt(&block("gun", "weapon-tech", &[("a", "theirs")]));
    let (mut store, _, _) = session(&[("source_data/w.gdt", &file()), ("source_data/w.gdtx", &side)]);
    store.set_schema(schema("weapon", &[("damage", "0")]));
    let gun = id(&store, "gun");
    let conflicts = store.restore_extension_values(
        gun,
        "weapon-tech",
        &[change("a", Some("was"), Some("mine")), change("damage", None, Some("1"))],
    );
    assert_eq!(
        conflicts,
        vec![
            "gun · a (weapon-tech): yours mine, w.gdtx now theirs, was was",
            "gun · damage (weapon-tech): not restored: its type's deffile declares it now, so it belongs in the GDT",
        ]
    );
    assert_eq!(store.extension_value(gun, "weapon-tech", "a").as_deref(), Some("mine"));
    assert_eq!(store.change_count(gun), 1);
}
