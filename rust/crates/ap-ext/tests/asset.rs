//! An asset's extensions over ap-model's store (Apex.Shots' ExtensionChecks editor part, RecordChecks editor part,
//! EditorPassChecks' export, folding and parts on a derived weapon, MainViewModel.Extensions' bulk on/off): values from
//! the asset's `.gdtx` block, inherited from the parent's block in another GDT, the switch and the rules, the writes
//! and their undo, the export, the simulator's values.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test fails by panicking")]

mod common;

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use ap_ext::asset::{self, AssetExtensions};
use ap_ext::manifest::Item;
use ap_ext::registry::Registry;
use ap_ext::{records, table};
use ap_gdt::encoding::GdtEncoding;
use ap_gdt::index::index;
use ap_gdt::stamp::Stamp;
use ap_model::history::BatchId;
use ap_model::record::{RecordId, Timestamp};
use ap_model::store::{AssetStore, BodySource, ExtensionWrite, GdtLoad, SidecarLoad};
use common::*;

#[derive(Clone, Default)]
struct Disk(Arc<RwLock<HashMap<PathBuf, Vec<u8>>>>);

impl BodySource for Disk {
    fn read(&self, path: &Path, range: Range<usize>) -> Option<Cow<'_, [u8]>> {
        let files = self.0.read().unwrap();
        let bytes = files.get(path)?;
        let end = range.end.min(bytes.len());
        Some(Cow::Owned(bytes[range.start.min(end)..end].to_vec()))
    }
}

fn path_of(name: &str) -> PathBuf {
    Path::new(r"C:\bo3").join(name)
}

fn block(asset: &str, ext: &str, values: &[(&str, &str)]) -> String {
    let mut s = format!("\t\"{asset}\" ( \"{ext}\" )\r\n\t{{\r\n");
    for (k, v) in values {
        s.push_str(&format!("\t\t\"{k}\" \"{v}\"\r\n"));
    }
    s.push_str("\t}\r\n");
    s
}

fn gdt(body: &str) -> String {
    format!("{{\r\n{body}}}\r\n")
}

const PARENT: &str = "{\r\n\t\"base_gun\" ( \"weapon.gdf\" )\r\n\t{\r\n\t\t\"displayName\" \"Base\"\r\n\t\t\"damage\" \"40\"\r\n\t}\r\n}\r\n";
const CHILD: &str = "{\r\n\t\"base_gun_up\" [ \"base_gun\" ]\r\n\t{\r\n\t\t\"damage\" \"80\"\r\n\t}\r\n\t\"solo_gun\" ( \"weapon.gdf\" )\r\n\t{\r\n\t\t\"displayName\" \"Solo\"\r\n\t}\r\n\t\"lonely_gun\" ( \"weapon.gdf\" )\r\n\t{\r\n\t\t\"displayName\" \"Lonely\"\r\n\t}\r\n}\r\n";

/// A store over `parent.gdt` and `child.gdt` with their `.gdtx` text, and the weapon-tech fixture merged with the
/// weapon schema.
struct Session {
    store: AssetStore,
    schemas: Arc<Vec<ap_ext::ExtensionSchema>>,
    _registry: Registry,
}

fn session(parentx: &str, childx: Option<&str>, extensions: &Path) -> Session {
    let disk = Disk::default();
    let enc = GdtEncoding::western();
    let mut files =
        vec![("parent.gdt", PARENT.to_owned()), ("parent.gdtx", parentx.to_owned()), ("child.gdt", CHILD.to_owned())];
    if let Some(c) = childx {
        files.push(("child.gdtx", c.to_owned()));
    }
    for (n, t) in &files {
        disk.0.write().unwrap().insert(path_of(n), t.as_bytes().to_vec());
    }
    let load = |name: &str| {
        let bytes = disk.0.read().unwrap()[&path_of(name)].clone();
        let side = ap_model::sidecar::path_for(&path_of(name));
        let sidecar = disk.0.read().unwrap().get(&side).cloned().map(|b| SidecarLoad {
            path: side.clone(),
            stamp: Some(Stamp::of(&b)),
            assets: index(&b, enc),
            recovered: false,
        });
        GdtLoad {
            name: name.to_owned(),
            path: Some(path_of(name)),
            stamp: Some(Stamp::of(&bytes)),
            assets: index(&bytes, enc),
            sidecar,
        }
    };
    let mut store = AssetStore::new(Arc::new(disk.clone()), enc);
    store.add_gdts(vec![load("parent.gdt"), load("child.gdt")]);
    store.resolve_types();
    let weapon = schema("weapon", &["damage", "displayName", "clipSize"]);
    store.set_schema(weapon.clone());
    let registry = Registry::load(extensions);
    let schemas = registry.for_type(&weapon);
    Session { store, schemas, _registry: registry }
}

fn t(ms: u64) -> Timestamp {
    Timestamp(ms)
}

impl Session {
    fn id(&self, name: &str) -> RecordId {
        self.store.find(name).unwrap()
    }

    fn ext(&self, name: &str) -> AssetExtensions {
        AssetExtensions::read(&self.store, self.id(name), self.schemas.clone())
    }

    fn get(&self, name: &str, key: &str) -> Option<String> {
        self.store.extension_value(self.id(name), "weapon-tech", key)
    }

    fn shown(&self, name: &str, key: &str) -> bool {
        let ext = self.ext(name);
        let (i, _) = ext.item(key).unwrap();
        let v = ext.visibility(i);
        for (s, section) in ext.schemas[i].sections.iter().enumerate() {
            if let Some(at) = section.items().iter().position(|it| it.key() == key) {
                return v.sections[s].1[at];
            }
        }
        false
    }

    fn value(&self, name: &str, key: &str) -> String {
        let ext = self.ext(name);
        let (i, item) = ext.item(key).unwrap();
        ext.blocks[i].value(item)
    }

    fn write(&mut self, name: &str, key: &str, value: &str, at: u64) {
        let ext = self.ext(name);
        asset::write_field(&mut self.store, &ext, key, value, false, t(at)).unwrap();
    }
}

const PARENTX: &str = "{\r\n\t\"base_gun\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtEnabled\" \"1\"\r\n\t\t\"wtFireTimeMs\" \"80\"\r\n\t}\r\n\t\"other_gun\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtTilt\" \"1,2\"\r\n\t}\r\n}\r\n";

#[test]
fn ap_ext_07_off_by_default_only_the_switch_shows_and_on_shows_the_rest() {
    let mut s = session(PARENTX, None, &group("main"));
    let ext = s.ext("solo_gun");
    let v = ext.visibility(0);
    let shown: usize = v.sections.iter().map(|(_, items)| items.iter().filter(|&&x| x).count()).sum();
    assert!(!v.on && shown == 1 && s.shown("solo_gun", "wtEnabled") && s.value("solo_gun", "wtEnabled") == "0");

    let gdt_before = s.store.values(s.id("solo_gun")).len();
    s.write("solo_gun", "wtEnabled", "1", 0);
    assert!(s.shown("solo_gun", "wtFireTimeMs") && s.shown("solo_gun", "wtSwayAdv"));
    assert_eq!(s.get("solo_gun", "wtEnabled").as_deref(), Some("1"));
    assert_eq!(s.store.values(s.id("solo_gun")).len(), gdt_before, "the switch goes to the .gdtx block, not the GDT");
    assert!(
        !s.shown("solo_gun", "wtLocoJogWeight")
            && !s.shown("solo_gun", "wtIkHands")
            && !s.shown("solo_gun", "wtAdditiveBulletMag")
    );
    s.write("solo_gun", "wtLocoJogLeaf", "186", 1);
    s.write("solo_gun", "wtIk", "1", 2);
    assert!(
        s.shown("solo_gun", "wtLocoJogWeight") && s.shown("solo_gun", "wtIkHands") && s.shown("solo_gun", "wtIkOrient")
    );
    s.write("solo_gun", "wtRecoil", "0", 3);
    assert!(!s.shown("solo_gun", "wtFireTimeMs") && !s.shown("solo_gun", "wtTilt") && s.shown("solo_gun", "wtRecoil"));
    assert_eq!(s.get("solo_gun", "wtRecoil").as_deref(), Some("0"));
    s.write("solo_gun", "wtRecoil", "1", 4);
    assert!(s.shown("solo_gun", "wtFireTimeMs"));
    assert_eq!(s.get("solo_gun", "wtRecoil"), None, "back to its default, a key the block didn't have goes again");
}

#[test]
fn ap_ext_11_an_edit_is_the_assets_change_and_undoes() {
    let mut s = session(PARENTX, None, &group("main"));
    s.write("solo_gun", "wtEnabled", "1", 0);
    s.write("solo_gun", "wtFireTimeMs", "63", 10_000);
    let id = s.id("solo_gun");
    assert_eq!(s.get("solo_gun", "wtFireTimeMs").as_deref(), Some("63"));
    assert_eq!(s.store.change_count(id), 2);
    assert!(s.store.changes(id).is_empty(), "the GDT record itself is untouched");
    s.store.undo_record(id, t(20_000));
    assert_eq!(s.value("solo_gun", "wtFireTimeMs"), "100");
    assert_eq!(s.get("solo_gun", "wtFireTimeMs"), None);
    s.store.redo_record(id);
    assert_eq!(s.get("solo_gun", "wtFireTimeMs").as_deref(), Some("63"));
    assert_eq!(s.store.undo_all(id, t(30_000)), 2);
    assert_eq!(s.get("solo_gun", "wtEnabled"), None);
}

#[test]
fn ap_ext_07_a_derived_weapon_inherits_overrides_and_reverts() {
    let mut s = session(PARENTX, None, &group("main"));
    let ext = s.ext("base_gun_up");
    let (i, fire) = ext.item("wtFireTimeMs").unwrap();
    assert!(s.shown("base_gun_up", "wtFireTimeMs"));
    assert_eq!(ext.blocks[i].value(fire), "80");
    assert_eq!(ext.blocks[i].parent_value(fire), Some("80"));
    assert!(!ext.blocks[i].holds(fire));
    assert_eq!(s.value("base_gun_up", "wtEnabled"), "1");
    assert!(s.store.extension_values(s.id("base_gun_up"), "weapon-tech").is_empty());

    s.write("base_gun_up", "wtFireTimeMs", "70", 0);
    assert_eq!(s.get("base_gun_up", "wtFireTimeMs").as_deref(), Some("70"));
    assert_eq!(s.get("base_gun", "wtFireTimeMs").as_deref(), Some("80"));
    // ↑ (the parent's value): the copy goes, so it inherits again.
    s.write("base_gun_up", "wtFireTimeMs", "80", 1);
    assert_eq!(s.get("base_gun_up", "wtFireTimeMs"), None);
    assert_eq!(s.value("base_gun_up", "wtFireTimeMs"), "80");

    let parent = s.id("base_gun");
    s.store
        .set_extension_value(parent, ExtensionWrite::new("weapon-tech", "wtFireTimeMs", Some("90")), false, t(2))
        .unwrap();
    assert_eq!(s.value("base_gun_up", "wtFireTimeMs"), "90", "a parent's edit reaches the derived weapon");
    s.store
        .set_extension_value(parent, ExtensionWrite::new("weapon-tech", "wtEnabled", Some("0")), false, t(3))
        .unwrap();
    assert!(!s.shown("base_gun_up", "wtFireTimeMs"), "the parent turned off turns the derived weapon off");
    assert_eq!(s.get("base_gun", "wtFireTimeMs").as_deref(), Some("90"), "values kept");
}

fn kick_row(i: u32) -> String {
    format!("{},0,{i},{},{:.1},0.{}5,1.{},1", i % 2, 90 + i, f64::from(i) * 0.5, i % 10, i % 10)
}

#[test]
fn ap_ext_12_a_table_reads_by_number_writes_one_to_n_and_undoes_in_one_step() {
    let odd1 = " 1, 0 ,3,93,1.5,0.35,1.3,1,";
    let odd3 = r"0,1,2,a\b,,,,";
    let parentx = gdt(&block(
        "base_gun",
        "weapon-tech",
        &[("wtEnabled", "1"), ("wtKick1", &kick_row(1)), ("wtKick2", &kick_row(2))],
    ));
    let childx = gdt(&(block(
        "solo_gun",
        "weapon-tech",
        &[
            ("wtEnabled", "1"),
            ("wtFireTimeMs", "63"),
            ("wtKick1", odd1),
            ("wtKick10", &kick_row(10)),
            ("wtKick3", odd3),
        ],
    ) + &block("lonely_gun", "weapon-tech", &[("wtKick1", &kick_row(4))])));
    let mut s = session(&parentx, Some(&childx), &group("main"));
    let ext = s.ext("solo_gun");
    let (i, item) = ext.item("wtKick#").unwrap();
    let Item::List(list) = item else { panic!("a table") };
    let rows = records::split(&ext.blocks[i].value(item));
    assert_eq!(rows, [odd1.to_owned(), odd3.to_owned(), kick_row(10)]);
    assert_eq!(table::count_text(list, rows.len()), "3 of 24");
    let v = table::validate(list, &rows, &exists);
    assert!(v.rows[1].is_some() && v.rows[0].is_none());
    assert!(v.table.as_deref().unwrap().starts_with(r"Row 2: Direction: ‘a\b’ is not a number."));

    // A cell edit: its row is written again (spacing and the trailing comma kept), and the rows are numbered 1..N.
    let mut edited = rows.clone();
    edited[0] =
        table::edit_cell(list, &rows[0], ap_ext::manifest::DisplayColumn::Combine(0), "1,0").unwrap_or(rows[0].clone());
    edited[0] = table::edit_cell(list, &edited[0], ap_ext::manifest::DisplayColumn::Column(3), "94").unwrap();
    let written = asset::write_records(&mut s.store, &ext, "wtKick#", &records::join(&edited), false, t(0)).unwrap();
    assert_eq!(written.changes.len(), 4);
    assert_eq!(s.get("solo_gun", "wtKick1").as_deref(), Some(" 1, 0 ,3,94,1.5,0.35,1.3,1,"));
    assert_eq!(s.get("solo_gun", "wtKick2").as_deref(), Some(odd3));
    assert_eq!(s.get("solo_gun", "wtKick3"), Some(kick_row(10)));
    assert_eq!(s.get("solo_gun", "wtKick10"), None);
    let id = s.id("solo_gun");
    s.store.undo_record(id, t(10_000));
    assert_eq!(s.get("solo_gun", "wtKick1").as_deref(), Some(odd1));
    assert_eq!(s.get("solo_gun", "wtKick3").as_deref(), Some(odd3));
    assert_eq!(s.get("solo_gun", "wtKick10"), Some(kick_row(10)));
    assert_eq!(s.get("solo_gun", "wtKick2"), None, "one undo step puts the keys back, numbers and all");

    // The Explorer counts a table with any bad row as one problem.
    assert_eq!(s.ext("solo_gun").count_problems(&exists), 1);

    // No rows, no keys.
    let lonely = s.ext("lonely_gun");
    asset::write_records(&mut s.store, &lonely, "wtKick#", "", false, t(20_000)).unwrap();
    assert!(s.store.extension_values(s.id("lonely_gun"), "weapon-tech").is_empty());

    // A derived weapon inherits its parent's table whole; editing it gives it its own table (every row).
    let up = s.ext("base_gun_up");
    let (ui, uitem) = up.item("wtKick#").unwrap();
    let parent_rows = records::join([kick_row(1), kick_row(2)]);
    assert_eq!(up.blocks[ui].value(uitem), parent_rows);
    assert_eq!(up.blocks[ui].parent_value(uitem), Some(parent_rows.as_str()));
    let mut mine = records::split(&parent_rows);
    mine[1] = table::edit_cell(list, &mine[1], ap_ext::manifest::DisplayColumn::Column(4), "9").unwrap();
    asset::write_records(&mut s.store, &up, "wtKick#", &records::join(&mine), false, t(30_000)).unwrap();
    assert_eq!(s.get("base_gun_up", "wtKick1"), Some(kick_row(1)));
    assert_eq!(s.get("base_gun", "wtKick2"), Some(kick_row(2)));
    // ↑ (the parent's table) drops the copy.
    let up = s.ext("base_gun_up");
    let w = asset::write_records(&mut s.store, &up, "wtKick#", &parent_rows, false, t(40_000)).unwrap();
    assert!(s.store.extension_values(s.id("base_gun_up"), "weapon-tech").is_empty());
    assert_eq!(w.shown, parent_rows);
    // Left with no rows of its own, it shows its parent's again.
    let up = s.ext("base_gun_up");
    let w = asset::write_records(&mut s.store, &up, "wtKick#", "", false, t(50_000)).unwrap();
    assert_eq!(w.shown, parent_rows);
    assert_eq!(
        asset::inherits_again_status("Kick patterns", "base_gun"),
        "Kick patterns has no rows of its own now, so it shows base_gun's again."
    );
}

const PASS_PARENT: &[(&str, &str)] =
    &[("wtEnabled", "1"), ("wtIk", "1"), ("wtKick1", "1,0,3,93,1.5,0.35,1.3,1"), ("wtSpringViewHip", "30,1,1,4,2")];

#[test]
fn ap_ext_16_the_export_of_a_derived_weapon_is_its_own_and_inherited_values() {
    let mut s = session(&gdt(&block("base_gun", "weapon-tech", PASS_PARENT)), None, &group("main"));
    s.write("base_gun_up", "wtFireTimeMs", "70", 0);
    let text = s.ext("base_gun_up").export_text(0, "base_gun_up").unwrap();
    assert_eq!(
        text,
        "[weapon:base_gun_up]\r\nwtFireTimeMs = 70\r\nwtSpringViewHip = 30,1,1,4,2\r\nwtKick1 = 1,0,3,93,1.5,0.35,1.3,1\r\nwtIk = 1\r\n"
    );
    let export = s.schemas[0].manifest.export.clone().unwrap();
    assert_eq!(
        ap_ext::export::copied_status(&export, "Weapon tech", "base_gun_up", &text),
        "Copied [weapon:base_gun_up]: 4 values, its own and the ones it inherits."
    );
    assert_eq!(s.ext("base_gun_up").exports().len(), 1);
    assert!(s.ext("solo_gun").exports().is_empty(), "offered only while on");
}

#[test]
fn ap_ext_10_folding_counts_own_and_inherited_values() {
    let s = session(&gdt(&block("base_gun", "weapon-tech", PASS_PARENT)), None, &group("main"));
    let solo = s.ext("solo_gun");
    let section = |title: &str| solo.schemas[0].sections.iter().find(|x| x.title == title).unwrap();
    assert_eq!(solo.set_count(0, section("Ammo hide")), 0);
    let up = s.ext("base_gun_up");
    assert_eq!(up.set_count(0, section("Hand IK")), 1);
    assert_eq!(solo.set_count(0, section("Hand IK")), 0);
}

#[test]
fn ap_ext_07_bulk_on_off_parents_first_and_followers_dont_hold_a_copy() {
    let mut s = session(PARENTX, None, &group("main"));
    let schemas = s.schemas.clone();
    let manifest = schemas[0].manifest.clone();
    let selection = [s.id("solo_gun"), s.id("base_gun_up"), s.id("base_gun")];
    let of = |_| schemas.clone();
    let switching = asset::switching(&s.store, &selection, &manifest, false, &of);
    let names: Vec<&str> = switching.iter().map(|(id, _)| s.store.record(*id).name()).collect();
    assert_eq!(names, ["base_gun", "base_gun_up"], "parents before the assets based on them");
    let done = asset::set_on(&mut s.store, &selection, &manifest, false, &of, BatchId(7), t(0));
    assert_eq!(done.switching, 2);
    assert_eq!(done.edited, [s.id("base_gun")]);
    assert_eq!(s.get("base_gun", "wtEnabled"), None, "it drops its own value to follow the default");
    assert!(!s.ext("base_gun_up").is_on(0));
    assert_eq!(
        asset::set_on_status(&manifest, false, &done, "Ctrl+Z"),
        "Turned off Weapon tech for 2 assets (1 by following its parent). Ctrl+Z undoes it."
    );
    let undone = s.store.undo_batch(&done.edited, BatchId(7), t(1));
    assert_eq!(undone.len(), 1);
    assert_eq!(s.get("base_gun", "wtEnabled").as_deref(), Some("1"));
    let base = [s.id("base_gun")];
    let none = asset::set_on(&mut s.store, &base, &manifest, true, &of, BatchId(8), t(2));
    assert_eq!(
        asset::set_on_status(&manifest, true, &none, "Ctrl+Z"),
        "Weapon tech is already on for every selected asset it applies to."
    );
}

#[test]
fn ap_brw_45_a_bulk_switch_is_one_placement_step_that_undoes_and_redoes_whole() {
    use ap_model::placement::Stepped;
    let mut s = session(PARENTX, None, &group("main"));
    let schemas = s.schemas.clone();
    let manifest = schemas[0].manifest.clone();
    let selection = [s.id("base_gun"), s.id("base_gun_up")];
    let of = |_| schemas.clone();
    let done = asset::set_on(&mut s.store, &selection, &manifest, false, &of, BatchId(9), t(0));
    assert_eq!(done.edited, [s.id("base_gun")]);
    s.store.record_switch(done.edited.clone(), BatchId(9), "Turned off".into(), "Turned back on".into(), t(1));
    assert!(!s.ext("base_gun_up").is_on(0));
    let Stepped::Placement { text, records } = s.store.undo(None, false, t(2)) else { panic!("a placement step") };
    assert_eq!(text, "Turned back on");
    assert_eq!(records, [s.id("base_gun")]);
    assert!(s.ext("base_gun_up").is_on(0), "the follower is on again with its parent");
    let Stepped::Placement { text, .. } = s.store.redo(None, false, t(3)) else { panic!("redo") };
    assert_eq!(text, "Turned off");
    assert!(!s.ext("base_gun_up").is_on(0));
    assert!(matches!(s.store.undo(None, true, t(4)), Stepped::Blocked), "a running save holds it");
}

#[test]
fn ap_cmp_extension_values_compare_as_the_editor_shows_them() {
    let s = session(&gdt(&block("base_gun", "weapon-tech", PASS_PARENT)), None, &group("main"));
    let ext = s.ext("base_gun_up");
    let (_, fire) = ext.item("wtFireTimeMs").unwrap();
    let (_, kick) = ext.item("wtKick#").unwrap();
    let (_, ik) = ext.item("wtIk").unwrap();
    let id = s.id("base_gun_up");
    assert_eq!(asset::effective(&s.store, id, "weapon-tech", fire), ("100".to_owned(), true));
    assert_eq!(asset::effective(&s.store, id, "weapon-tech", ik), ("1".to_owned(), true));
    assert_eq!(asset::effective(&s.store, id, "weapon-tech", kick), ("1,0,3,93,1.5,0.35,1.3,1\n".to_owned(), true));
    assert_eq!(asset::effective(&s.store, s.id("base_gun"), "weapon-tech", ik), ("1".to_owned(), false));
}

#[test]
fn ap_ext_19_the_simulator_is_asked_with_every_value_in_row_order() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("sim-fixture");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join(ap_ext::loader::FILE_NAME),
        r#"{ "apexSchema": 1, "id": "sim-fixture", "version": "1.0", "targets": ["weapon"], "enabledBy": "fxEnabled",
          "simulator": { "module": "sim-fixture.dll" },
          "sections": [ { "title": "Fixture",
            "fields": [ { "key": "fxEnabled", "kind": "toggle", "default": 0 }, { "key": "fxGain", "kind": "number", "default": 1 },
                        { "key": "fxMode", "kind": "text" }, { "key": "fxNote", "kind": "text" } ],
            "records": [ { "key": "fxRow#", "columns": [ { "name": "a", "kind": "number" } ] } ] } ] }"#,
    )
    .unwrap();
    let mut s = session(PARENTX, None, dir.path());
    assert!(s.ext("solo_gun").simulator_requests().is_empty(), "an asset the extension is off for asks for nothing");
    assert!(s.ext("solo_gun").has_simulator_extension());
    s.write("solo_gun", "fxEnabled", "1", 0);
    s.write("solo_gun", "fxNote", "hello", 1);
    let ext = s.ext("solo_gun");
    asset::write_records(&mut s.store, &ext, "fxRow#", "3\n4\n", false, t(2)).unwrap();
    let requests = s.ext("solo_gun").simulator_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].extension.id, "sim-fixture");
    let got: Vec<(&str, &str)> = requests[0].values.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(
        got,
        [("fxEnabled", "1"), ("fxGain", "1"), ("fxMode", ""), ("fxNote", "hello"), ("fxRow1", "3"), ("fxRow2", "4")]
    );
    s.write("solo_gun", "fxEnabled", "0", 3);
    assert!(s.ext("solo_gun").simulator_requests().is_empty(), "switched off again, it asks for nothing");
}

#[test]
fn ap_ext_09_the_header_tooltip_names_the_manifest_and_the_gdtx() {
    let wt = weapon_tech();
    let tip = asset::extension_tip(&wt, "child.gdtx");
    assert!(tip.starts_with("Added by the weapon-tech 0.1.0-fixture extension ("));
    assert!(tip.ends_with("These values are saved in child.gdtx beside the GDT; APE doesn't read that file."));
    assert_eq!(
        asset::origin_text("weapon-tech", "ar_ak47_h1.gdtx"),
        "From the weapon-tech extension. Saved in ar_ak47_h1.gdtx, beside the GDT."
    );
    assert_eq!(asset::search_text(&wt), "weapon-tech weapon tech Weapon tech");
}

#[test]
fn recoil_selects_only_matching_providers_and_respects_the_preference() {
    let dir = tempfile::tempdir().unwrap();
    for (id, kind) in [("aaa", Some("other")), ("bbb", None), ("ccc", Some("weapon-recoil"))] {
        let folder = dir.path().join(id);
        std::fs::create_dir_all(&folder).unwrap();
        let mut simulator = serde_json::json!({"module":"test.dll"});
        if let Some(kind) = kind {
            simulator["kind"] = kind.into();
            simulator["bindings"] = serde_json::json!({"fireIntervalMs":id});
        }
        let manifest = serde_json::json!({"apexSchema":1,"id":id,"version":"1","targets":["weapon"],
            "simulator":simulator,"sections":[{"title":"Test","fields":[{"key":id,"kind":"number"}]}]});
        std::fs::write(folder.join("extension.json"), manifest.to_string()).unwrap();
    }
    let s = session(PARENTX, None, dir.path());
    let ext = s.ext("solo_gun");
    assert_eq!(ext.recoil_request(None).unwrap().extension.id, "bbb");
    assert_eq!(ext.recoil_request(Some("aaa")).unwrap().extension.id, "bbb");
    let provider = ext.recoil_request(Some("ccc")).unwrap().extension;
    assert_eq!(provider.simulator.as_ref().unwrap().bindings["fireIntervalMs"], "ccc");
}

#[test]
fn disabling_an_extension_preserves_parent_and_child_data() {
    let mut s = session(PARENTX, None, &group("main"));
    let registry = Arc::new(Registry::load(&group("main")));
    let weapon = schema("weapon", &["damage", "displayName", "clipSize"]);
    let revision = s.store.revision();
    let disabled = registry.enabled(&["weapon-tech".to_owned()].into());
    assert!(disabled.manifest("weapon-tech").is_none());
    s.schemas = disabled.for_type(&weapon);
    assert!(s.ext("base_gun_up").item("wtFireTimeMs").is_none());
    assert!(s.ext("base_gun_up").simulator_requests().is_empty());
    s.schemas = registry.enabled(&Default::default()).for_type(&weapon);
    assert_eq!(s.value("base_gun_up", "wtFireTimeMs"), "80");
    assert!(s.store.extension_values(s.id("base_gun_up"), "weapon-tech").is_empty());
    assert_eq!(s.store.revision(), revision);
}
