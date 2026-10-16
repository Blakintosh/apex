//! What the watcher's on-disk changes do to the session (AP-SAVE-25, AP-SAVE-26).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

mod model_support;

use ap_model::store::ExtensionWrite;
use ap_model::store::StoreEvent;
use model_support::*;

fn file() -> String {
    gdt(&[
        root("edited", "weapon", &[("k", "1")]),
        root("viewed", "weapon", &[("k", "1")]),
        root("unread", "weapon", &[("k", "1")]),
        root("renamed", "weapon", &[("k", "1")]),
    ]
    .concat())
}

fn changed_on_disk() -> String {
    gdt(&[
        root("edited", "weapon", &[("k", "2"), ("j", "2")]),
        root("viewed", "weapon", &[("k", "2")]),
        root("unread", "weapon", &[("k", "2")]),
        root("renamed", "material", &[("k", "2")]),
        root("added", "weapon", &[]),
    ]
    .concat())
}

#[test]
fn ap_save_25_a_reload_merges_by_the_rules() {
    let (mut store, disk, g) = session(&[("source_data/w.gdt", &file())]);
    let (edited, viewed, unread, renamed) =
        (id(&store, "edited"), id(&store, "viewed"), id(&store, "unread"), id(&store, "renamed"));
    store.set_value(edited, "k", Some("mine"), false, t(0));
    store.capture_baseline(viewed);
    store.rename(renamed, "now_called", &[]).unwrap();
    let made = store.create_asset("made_here", "weapon", g[0]).unwrap();

    disk.put(&path_of("source_data/w.gdt"), changed_on_disk().into_bytes());
    let report = store.apply_disk_batch(vec![disk_change(&disk, "source_data/w.gdt")], &[]);
    assert_eq!(
        report.status(|g| store.gdt(g).assets().len()).as_deref(),
        Some("Reloaded source_data/w.gdt: it changed on disk (6 assets)")
    );
    // Edited keeps its values (and its baseline: a save reports the overlap).
    assert_eq!(store.value(edited, "k"), Some("mine"));
    assert_eq!(store.value(edited, "j"), None);
    // Viewed, not edited: reads as the file now, and that is its baseline.
    assert_eq!(store.value(viewed, "k"), Some("2"));
    assert_eq!(store.change_count(viewed), 0);
    assert_eq!(report.rebased, vec![viewed]);
    // Never read: reads the new body when asked.
    assert!(!store.record(unread).is_materialized());
    assert_eq!(store.value(unread, "k"), Some("2"));
    // A session rename wins over the file's header; the record is the same one.
    assert_eq!(store.record(renamed).name(), "now_called");
    assert_eq!(store.record(renamed).type_name(), "weapon");
    // Made this session: left alone. Added on disk: appears.
    assert!(store.record(made).is_live());
    assert!(store.find("added").is_some());
    assert_eq!(store.gdt(g[0]).stamp(), Some(ap_gdt::stamp::Stamp::of(changed_on_disk().as_bytes())));
}

#[test]
fn ap_save_25_an_asset_gone_from_the_file_goes_unless_it_has_edits() {
    let (mut store, disk, _) = session(&[("source_data/w.gdt", &file())]);
    let edited = id(&store, "edited");
    let viewed = id(&store, "viewed");
    store.set_value(edited, "k", Some("mine"), false, t(0));
    store.take_events();
    disk.put(&path_of("source_data/w.gdt"), gdt(&root("unread", "weapon", &[])).into_bytes());
    store.apply_disk_batch(vec![disk_change(&disk, "source_data/w.gdt")], &[]);
    assert!(store.record(edited).is_live(), "an asset with unsaved edits is never dropped by a reload");
    assert!(!store.record(viewed).is_live());
    assert!(store.take_events().contains(&StoreEvent::Removed { record: viewed }));
}

#[test]
fn ap_save_25_a_file_the_session_already_wrote_is_skipped() {
    let (mut store, disk, _) = session(&[("source_data/w.gdt", &file())]);
    store.set_value(id(&store, "edited"), "k", Some("2"), false, t(0));
    save_all(&mut store, &disk);
    let report = store.apply_disk_batch(vec![disk_change(&disk, "source_data/w.gdt")], &[]);
    assert!(report.is_empty());
}

#[test]
fn ap_save_25_a_moved_asset_stays_moved_and_its_ghost_follows_the_file() {
    let other = gdt(&root("x", "weapon", &[]));
    let (mut store, disk, g) = session(&[("source_data/w.gdt", &file()), ("source_data/o.gdt", &other)]);
    let unread = id(&store, "unread");
    store.move_into(&[unread], g[1], t(0)).unwrap();
    // Another program adds an asset in front, moving every offset.
    let shifted = gdt(&[
        root("front", "weapon", &[("pad", "xxxxxxxxxxxxxxxx")]),
        file()[3..file().len() - 3].to_owned(),
    ]
    .concat());
    disk.put(&path_of("source_data/w.gdt"), shifted.into_bytes());
    store.apply_disk_batch(vec![disk_change(&disk, "source_data/w.gdt")], &[]);
    assert_eq!(store.record(unread).gdt(), g[1]);
    assert_eq!(store.all_named("unread").len(), 1, "the file's copy isn't read back in");
    save_all(&mut store, &disk);
    assert!(!disk.text("source_data/w.gdt").contains("\"unread\""));
    assert!(disk.text("source_data/o.gdt").contains("\"unread\""));
}

#[test]
fn ap_save_fix_a_gdt_deleted_on_disk_keeps_unsaved_edits() {
    let (mut store, disk, g) = session(&[("source_data/w.gdt", &file())]);
    let edited = id(&store, "edited");
    let viewed = id(&store, "viewed");
    store.set_value(edited, "k", Some("mine"), false, t(0));
    let made = store.create_asset("made_here", "weapon", g[0]).unwrap();
    disk.remove(&path_of("source_data/w.gdt"));
    let report = store.apply_disk_batch(Vec::new(), &["source_data/w.gdt".to_owned()]);
    assert_eq!(report.kept.len(), 1);
    assert!(store.gdt(g[0]).is_live());
    assert!(store.record(edited).is_live() && store.record(made).is_live());
    assert!(!store.record(viewed).is_live());
    assert_eq!(store.value(edited, "k"), Some("mine"));
    // The next save creates the file again with what was kept, written whole.
    let plan = store.plan_save(Some(std::path::Path::new(ROOT)), &[]);
    assert!(plan.files[0].is_new_file());
    save_all(&mut store, &disk);
    let text = disk.text("source_data/w.gdt");
    assert!(text.contains("\"edited\"") && text.contains("\"mine\"") && text.contains("\"made_here\""), "{text}");
    assert!(!text.contains("\"viewed\""));
}

#[test]
fn ap_save_25_a_gdt_deleted_on_disk_with_nothing_unsaved_goes() {
    let (mut store, _, g) = session(&[("source_data/w.gdt", &file())]);
    store.take_events();
    let report = store.apply_disk_batch(Vec::new(), &["source_data/W.gdt".to_owned()]);
    assert_eq!(report.status(|_| 0).as_deref(), Some("Removed source_data/W.gdt: it was deleted on disk"));
    assert!(!store.gdt(g[0]).is_live());
    assert!(store.find("edited").is_none());
    assert!(store.take_events().contains(&StoreEvent::GdtRemoved { gdt: g[0] }));
}

#[test]
fn ap_save_26_a_gdtx_arriving_later_is_read_and_edited_blocks_keep_their_edits() {
    let (mut store, disk, g) = session(&[("source_data/w.gdt", &file())]);
    let edited = id(&store, "edited");
    store.set_extension_value(edited, ExtensionWrite::new("weapon-tech", "a", Some("mine")), false, t(0)).unwrap();
    let side =
        gdt(&[block("edited", "weapon-tech", &[("a", "theirs")]), block("viewed", "weapon-tech", &[("b", "1")])]
            .concat());
    disk.put(&path_of("source_data/w.gdtx"), side.into_bytes());
    let report = store.apply_disk_batch(vec![disk_change(&disk, "source_data/w.gdtx")], &[]);
    assert_eq!(report.sidecars, vec!["source_data/w.gdtx".to_owned()]);
    assert_eq!(report.status(|_| 0).as_deref(), Some("Reloaded source_data/w.gdtx: it changed on disk"));
    // The session's block is the file's now; its value is the session's edit.
    assert_eq!(store.extension_value(edited, "weapon-tech", "a").as_deref(), Some("mine"));
    assert_eq!(store.extension_value(id(&store, "viewed"), "weapon-tech", "b").as_deref(), Some("1"));
    assert_eq!(store.gdt(g[0]).sidecar().unwrap().blocks().len(), 2);
    // Gone from disk again: the edited block stays, as new.
    let report = store.apply_disk_batch(Vec::new(), &["source_data/w.gdtx".to_owned()]);
    assert_eq!(report.sidecars.len(), 1);
    assert_eq!(store.gdt(g[0]).sidecar().unwrap().blocks().len(), 1);
}
