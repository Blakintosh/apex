use ap_files::session::{JournalChange as Change, JournalEntry, OP_SET, OP_TABS};
use ap_model::record::Timestamp;

use super::*;
use crate::persist::journal_map::{self, compact, tabs_entry};
use crate::persist::test_store::{A, store, store_with};

fn set(gdt: &str, name: &str, key: &str, old: Option<&str>, new: Option<&str>) -> JournalEntry {
    JournalEntry {
        gdt: Some(gdt.into()),
        name: Some(name.into()),
        changes: Some(vec![Change { key: key.into(), old: old.map(Into::into), new: new.map(Into::into) }]),
        ..JournalEntry::new(OP_SET)
    }
}

#[test]
fn ap_sess_09_a_session_journaled_compactly_replays_to_the_same_session() {
    let mut s = store();
    let gun = s.find("gun").unwrap();
    s.set_value(gun, "damage", Some("45"), false, Timestamp(1));
    let a = s.find_gdt("source_data/a.gdt").unwrap();
    let fresh = s.create_asset("fresh", "bulletweapon", a).unwrap();
    s.set_value(fresh, "name", Some("Fresh"), false, Timestamp(2));
    s.rename(gun, "gun2", &[]).unwrap();
    let nade = s.find("nade").unwrap();
    s.delete(nade, Timestamp(3)).unwrap();
    let journal = compact(&s, JournalEntry::head("k"), &[], tabs_entry(&s, &[(fresh, false)], Some(0)));

    let mut next = store();
    let r = replay(&mut next, &journal);
    assert!(r.unapplied.is_empty() && r.conflicts.is_empty(), "{r:?}");
    let gun2 = next.find("gun2").expect("renamed");
    assert_eq!(next.value(gun2, "damage"), Some("45"));
    assert!(next.find("gun").is_none() && next.find("nade").is_none());
    let fresh2 = next.find("fresh").expect("made");
    assert_eq!(next.value(fresh2, "name"), Some("Fresh"));
    assert_eq!(next.session_change_count(), s.session_change_count());
    let tabs = r.tabs.expect("tabs");
    assert_eq!(tabs.op, OP_TABS);
    assert_eq!(tabs.tabs.unwrap()[0].name, "fresh");
}

#[test]
fn ap_sess_09_the_users_value_wins_and_a_changed_gdt_is_reported() {
    // The GDT now says 42 where the user had edited 40 to 45.
    let changed = String::from_utf8(A.to_vec()).unwrap().replace("\"40\"", "\"42\"");
    let mut s = store_with(changed.as_bytes());
    let r = replay(&mut s, &[set("source_data/a.gdt", "gun", "damage", Some("40"), Some("45"))]);
    let gun = s.find("gun").unwrap();
    assert_eq!(s.value(gun, "damage"), Some("45"));
    assert_eq!(r.conflicts, vec!["gun · damage: yours 45, GDT now 42, was 40".to_owned()]);
    let (text, detail, review) = restore_notice(&r).unwrap();
    assert_eq!(text, "1 restored value changed in its GDT since you edited it. Your value is kept.");
    assert!(review && detail.contains("GDT now 42"));
}

#[test]
fn ap_sess_09_what_cannot_apply_is_kept_and_named() {
    let mut s = store();
    let r = replay(
        &mut s,
        &[
            set("source_data/gone.gdt", "ghost", "damage", Some("1"), Some("2")),
            set("source_data/a.gdt", "nobody", "damage", Some("1"), Some("2")),
        ],
    );
    assert_eq!(r.unapplied.len(), 2);
    assert_eq!(r.unapplied_assets, vec!["ghost".to_owned(), "nobody".to_owned()]);
    let (text, _, review) = restore_notice(&r).unwrap();
    assert_eq!(
        text,
        "Couldn't restore changes to ghost and 1 more: not in any loaded GDT. Apex keeps them and tries again next launch."
    );
    assert!(!review);
    // Kept in the next journal, so a later launch can still apply them.
    let list = compact(&s, JournalEntry::head("k"), &r.unapplied, journal_map::tabs_entry(&s, &[], None));
    assert_eq!(list.iter().filter(|e| e.op == OP_SET).count(), 2);
}

#[test]
fn ap_sess_09_the_newest_set_wins() {
    let mut s = store();
    replay(
        &mut s,
        &[
            set("source_data/a.gdt", "gun", "damage", Some("40"), Some("41")),
            set("source_data/a.gdt", "gun", "damage", Some("40"), Some("47")),
        ],
    );
    assert_eq!(s.value(s.find("gun").unwrap(), "damage"), Some("47"));
}

#[test]
fn ap_shell_42_restored_lines() {
    assert_eq!(restored_line(0, true), None);
    assert_eq!(restored_line(1, true).as_deref(), Some("Restored 1 change from your last session"));
    assert_eq!(restored_line(1200, false).as_deref(), Some("Restored 1,200 changes after Apex closed unexpectedly"));
}
