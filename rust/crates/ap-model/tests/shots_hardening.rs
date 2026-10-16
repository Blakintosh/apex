//! AP-SHOTS-60: extension data under failure, at the model level (the `hardening` group of Apex.Shots). The file-level
//! halves (a leftover `.apex-tmp`, a locked GDT with a saved `.gdtx`, a sidecar that fails its check) are the
//! `ap-files` save tests; the dialogs are Chase scenarios.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

mod model_support;

use std::path::Path;

use ap_model::store::ExtensionWrite;
use model_support::*;

fn weapons() -> String {
    gdt(&[root("ar_foo_zm", "weapon", &[("damage", "30")]), root("ar_bar_zm", "weapon", &[("damage", "20")])].concat())
}

fn root_path() -> Option<&'static Path> {
    Some(Path::new(ROOT))
}

fn ext(name: &str, pairs: &[(&str, &str)]) -> String {
    block(name, "weapon-tech", pairs)
}

#[test]
fn ap_shots_60_a_copy_skips_the_name_an_orphan_block_has_and_reads_the_sources_values() {
    let side = gdt(&[ext("ar_foo_zm", &[("wtKick1", "0.5")]), ext("ar_foo_zm_copy", &[("wtKick1", "0.9")])].concat());
    let (mut store, _disk, _) = session(&[("source_data/w.gdt", &weapons()), ("source_data/w.gdtx", &side)]);
    let foo = id(&store, "ar_foo_zm");
    assert_eq!(store.orphan_block_file("ar_foo_zm_copy").as_deref(), Some("w.gdtx"));
    let dup = store.duplicate(foo).unwrap();
    let name = store.record(dup).name().to_owned();
    assert_eq!(name, "ar_foo_zm_copy2");
    assert_eq!(store.extension_value(dup, "weapon-tech", "wtKick1").as_deref(), Some("0.5"));
    // The orphan keeps its own block.
    assert_eq!(store.orphan_block_file("ar_foo_zm_copy").as_deref(), Some("w.gdtx"));
}

#[test]
fn ap_shots_60_renaming_onto_an_orphans_name_replaces_the_orphan() {
    let side = gdt(&[ext("ar_foo_zm", &[("wtKick1", "0.5")]), ext("ghost_gun", &[("wtKick1", "0.9")])].concat());
    let (mut store, disk, _) = session(&[("source_data/w.gdt", &weapons()), ("source_data/w.gdtx", &side)]);
    let bar = id(&store, "ar_bar_zm");
    store.set_extension_value(bar, ExtensionWrite::new("weapon-tech", "wtEnabled", Some("1")), false, t(0)).unwrap();
    store.rename(bar, "ghost_gun", &[]).unwrap();
    assert_eq!(store.extension_value(bar, "weapon-tech", "wtEnabled").as_deref(), Some("1"));
    assert_eq!(store.extension_value(bar, "weapon-tech", "wtKick1"), None, "the orphan's value is not the asset's");
    save_all(&mut store, &disk);
    let text = disk.text("source_data/w.gdtx");
    assert!(!text.contains("\"wtKick1\" \"0.9\""), "{text}");
    assert_eq!(text.matches("\"ghost_gun\" ( \"weapon-tech\" )").count(), 1, "{text}");
    assert!(text.contains("\"wtEnabled\" \"1\""));
}

#[test]
fn ap_shots_60_a_block_holding_a_key_twice_keeps_every_line_when_a_numbered_key_is_added() {
    let side = "{\r\n\t\"ar_foo_zm\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtKick2\" \"b\"\r\n\t\t\"wtKick1\" \"a\"\r\n\t\t\"wtKick2\" \"c\"\r\n\t}\r\n}\r\n";
    let (mut store, disk, _) = session(&[("source_data/w.gdt", &weapons()), ("source_data/w.gdtx", side)]);
    let foo = id(&store, "ar_foo_zm");
    store.set_extension_value(foo, ExtensionWrite::new("weapon-tech", "wtKick3", Some("d")), false, t(0)).unwrap();
    let plan = store.plan_save(root_path(), &[]);
    assert!(plan.problems.is_empty(), "{:?}", plan.problems);
    save_all(&mut store, &disk);
    let want = side.replace("\t\t\"wtKick2\" \"c\"\r\n", "\t\t\"wtKick2\" \"c\"\r\n\t\t\"wtKick3\" \"d\"\r\n");
    assert_eq!(disk.text("source_data/w.gdtx"), want);
}

#[test]
fn ap_shots_60_a_sorted_rewrite_keeps_the_bytes_of_a_value_it_did_not_change() {
    let mut side =
        b"{\r\n\t\"ar_foo_zm\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtKick2\" \"x\"\r\n\t\t\"wtName\" \"".to_vec();
    let odd = [0x81u8, 0x8D, 0x8F, 0x90, 0x9D, 0xE9, 0xC3, 0xA9];
    side.extend_from_slice(&odd);
    side.extend_from_slice(b"\"\r\n\t\t\"wtKick1\" \"a\"\r\n\t}\r\n}\r\n");
    let (mut store, disk, _) = session(&[("source_data/w.gdt", &weapons())]);
    disk.put(&path_of("source_data/w.gdtx"), side);
    // The session was built before the sidecar existed on disk; load it as the watcher would.
    let loads = vec![load_of(&disk, "source_data/w.gdt")];
    let mut store2 = ap_model::store::AssetStore::new(std::sync::Arc::new(disk.clone()), enc());
    store2.add_gdts(loads);
    drop(store);
    store = store2;
    let foo = id(&store, "ar_foo_zm");
    store.set_extension_value(foo, ExtensionWrite::new("weapon-tech", "wtKick3", Some("d")), false, t(0)).unwrap();
    save_all(&mut store, &disk);
    let bytes = disk.get(&path_of("source_data/w.gdtx")).unwrap();
    assert!(bytes.windows(odd.len()).any(|w| w == odd), "the untouched value keeps its bytes");
    assert!(String::from_utf8_lossy(&bytes).contains("\"wtKick3\" \"d\""));
}
