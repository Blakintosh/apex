//! The search over real store records: `prop:` reads the `.gdtx` values of an asset's extensions as well as its own
//! (AP-BRW-21).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

mod model_support;

use ap_model::query::{matches, parse};
use ap_model::view::RecordView;
use model_support::*;

#[test]
fn ap_brw_21_prop_reads_gdtx_values_keys_and_values() {
    let gdt_text = gdt(&[root("gun", "weapon", &[("damage", "30")]), root("plain", "weapon", &[("damage", "30")])].concat());
    let (mut store, disk, _) = session(&[("source_data/w.gdt", &gdt_text)]);
    let side = gdt(&block("gun", "weapon-tech", &[("wtKick1", "4.5"), ("wtName", "Big Kick")]));
    disk.put(&path_of("source_data/w.gdtx"), side.into_bytes());
    store.apply_disk_batch(vec![disk_change(&disk, "source_data/w.gdtx")], &[]);

    let view = |name: &str| RecordView { store: &store, id: id(&store, name), problems: false };
    let hit = |name: &str, q: &str| matches(&view(name), &parse(q));
    // A key the extension holds, by key alone, by a comparison, by value in any key, by contains.
    assert!(hit("gun", "prop:wtkick1"));
    assert!(hit("gun", "prop:wtKick1>=4"));
    assert!(!hit("gun", "prop:wtKick1>5"));
    assert!(hit("gun", "prop:=4.5"));
    assert!(hit("gun", "prop:wtName~kick"));
    // The GDT's own keys still work, and an asset with no block holds none of these.
    assert!(hit("gun", "prop:damage=30"));
    assert!(!hit("plain", "prop:wtkick1"));
    assert!(hit("plain", "prop:damage=30"));
}
