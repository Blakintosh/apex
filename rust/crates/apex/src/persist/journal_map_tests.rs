use ap_files::session::{OP_ADD, OP_HEAD, OP_REN, OP_SET, OP_TABS};
use ap_model::record::Timestamp;

use super::*;
use crate::persist::test_store::store;

fn ops(entries: &[JournalEntry]) -> Vec<&str> {
    entries.iter().map(|e| e.op.as_str()).collect()
}

#[test]
fn ap_sess_06_an_op_names_its_asset_as_it_was_when_it_was_made() {
    let mut s = store();
    let a = s.find_gdt("source_data/a.gdt").unwrap();
    let id = s.create_asset("fresh", "bulletweapon", a).unwrap();
    s.rename(id, "renamed", &[]).unwrap();
    let ops = s.ops();
    let add = op_entry(&s, ops, 0);
    assert_eq!((add.op.as_str(), add.name.as_deref(), add.gdt.as_deref()), (OP_ADD, Some("fresh"), Some("source_data/a.gdt")));
    assert_eq!(add.type_.as_deref(), Some("bulletweapon"));
    let ren = op_entry(&s, ops, 1);
    assert_eq!((ren.op.as_str(), ren.name.as_deref(), ren.to.as_deref()), (OP_REN, Some("fresh"), Some("renamed")));
}

#[test]
fn ap_sess_07_a_set_is_the_whole_difference_and_lands_once() {
    let mut s = store();
    let gun = s.find("gun").unwrap();
    let mut j = Journaled::default();
    let tabs = tabs_entry(&s, &[], None);
    j.reset(&s, tabs.clone());
    s.set_value(gun, "damage", Some("45"), false, Timestamp(1));
    let first = j.diff(&s, tabs.clone()).unwrap();
    assert_eq!(ops(&first), [OP_SET]);
    let ch = first[0].changes.clone().unwrap();
    assert_eq!((ch[0].key.as_str(), ch[0].old.as_deref(), ch[0].new.as_deref()), ("damage", Some("40"), Some("45")));
    // Nothing new: nothing written.
    assert!(j.diff(&s, tabs.clone()).unwrap().is_empty());
    // Back to the baseline: an empty set says so.
    s.set_value(gun, "damage", Some("40"), false, Timestamp(5000));
    let back = j.diff(&s, tabs.clone()).unwrap();
    assert_eq!(ops(&back), [OP_SET]);
    assert!(back[0].changes.as_ref().unwrap().is_empty());
    assert!(j.diff(&s, tabs).unwrap().is_empty());
}

#[test]
fn ap_sess_06_ops_land_before_values_and_an_undone_op_asks_for_a_rewrite() {
    let mut s = store();
    let gun = s.find("gun").unwrap();
    let mut j = Journaled::default();
    j.reset(&s, tabs_entry(&s, &[], None));
    s.set_value(gun, "damage", Some("45"), false, Timestamp(1));
    s.rename(gun, "gun2", &[]).unwrap();
    let tabs = tabs_entry(&s, &[(gun, false)], Some(0));
    let out = j.diff(&s, tabs.clone()).unwrap();
    // The rename first, so a replay finds the asset by its new name for the set (which names it so).
    assert_eq!(ops(&out)[..2], [OP_REN, OP_SET]);
    assert_eq!(out[1].name.as_deref(), Some("gun2"));
    assert_eq!(out.last().map(|e| e.op.as_str()), Some(OP_TABS));
    // Discarding takes the rename back: only a rewrite says what is left.
    s.discard_all();
    assert!(j.diff(&s, tabs).is_none());
}

#[test]
fn ap_sess_compact_holds_head_ops_sets_and_tabs() {
    let mut s = store();
    let gun = s.find("gun").unwrap();
    s.set_value(gun, "damage", Some("45"), false, Timestamp(1));
    let a = s.find_gdt("source_data/a.gdt").unwrap();
    s.create_asset("fresh", "bulletweapon", a).unwrap();
    let list = compact(&s, JournalEntry::head("live-x"), &[], tabs_entry(&s, &[(gun, true)], Some(0)));
    assert_eq!(ops(&list), [OP_HEAD, OP_ADD, OP_SET, OP_TABS]);
    let tabs = list.last().unwrap();
    assert_eq!(tabs.active, Some(0));
    assert!(tabs.tabs.as_ref().unwrap()[0].preview);
}
