//! The manifest loader (Apex.Shots' ExtensionChecks, RecordChecks, EditorPassChecks, GdtxGrammarChecks and
//! SimulatorHardeningChecks, the loader's parts): what loads, what each mistake costs, and the fixes.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test fails by panicking")]

mod common;

use std::time::Instant;

use ap_ext::loader::{self, FILE_NAME, SCHEMA_VERSION};
use ap_ext::manifest::{DisplayColumn, Item, Problem};
use ap_ext::{Diagnostic, Manifest};
use ap_gdf::PropertyKind;
use common::*;

fn said(diagnostics: &[Diagnostic], ext: &str) -> String {
    diagnostics
        .iter()
        .filter(|d| d.extension == ext)
        .map(|d| format!("{:?}: {}", d.problem, d.message))
        .collect::<Vec<_>>()
        .join(" | ")
}

fn load_one(json: &str) -> (Option<Manifest>, Vec<Diagnostic>) {
    load_named("x", json)
}

fn load_named(name: &str, json: &str) -> (Option<Manifest>, Vec<Diagnostic>) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join(name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(FILE_NAME), json).unwrap();
    let mut loaded = loader::load_all(dir.path());
    (if loaded.manifests.is_empty() { None } else { Some(loaded.manifests.remove(0)) }, loaded.diagnostics)
}

#[test]
fn ap_ext_01_the_weapon_tech_fixture_loads_clean() {
    let wt = weapon_tech();
    let fields: Vec<_> = wt.fields().collect();
    assert_eq!(wt.id, "weapon-tech");
    assert_eq!(wt.enabled_by.as_deref(), Some("wtEnabled"));
    assert!(wt.notes.is_empty());
    assert!(fields.len() >= 60);
    assert!(fields.iter().all(|f| f.def.extension == "weapon-tech" && f.def.key.starts_with("wt")));
    let f = |k: &str| &fields.iter().find(|f| f.def.key == k).unwrap().def;
    assert!(f("wtEnabled").kind == PropertyKind::Toggle && f("wtEnabled").default == "0");
    assert_eq!(f("wtRecoil").default, "1");
    let fire = f("wtFireTimeMs");
    assert!(fire.kind == PropertyKind::Number && fire.default == "100" && fire.step == 1.0 && !fire.has_range());
    let strides = f("wtLocoWalkStrides");
    assert!(strides.is_integer && strides.min == 1.0 && strides.max == 64.0 && strides.has_range());
    assert!(f("wtIdleActiveAnim").kind == PropertyKind::AssetRef && f("wtIdleActiveAnim").ref_type == "xanim");
    assert!(f("wtIkHands").kind == PropertyKind::Choice && f("wtIkHands").default == "lr");
    assert_eq!(f("wtIkHands").choices, ["l", "r", "lr"]);
    assert_eq!(f("wtCamShakeAngles").default, "-1");
    assert!(f("wtSource").kind == PropertyKind::AssetRef && f("wtSource").ref_type == "weapon");
    assert!(f("wtKickMaintain").min == 0.0 && f("wtKickMaintain").max == 1.0);
    assert_eq!(f("wtSwayAdvFire").default, "300,200,200,0.5,0.5");
}

#[test]
fn ap_ext_02_the_weapon_target_is_every_weapon_type_and_nothing_else() {
    let wt = weapon_tech();
    for t in [
        "weapon",
        "bulletweapon",
        "projectileweapon",
        "dualwieldweapon",
        "dualwieldprojectileweapon",
        "grenadeweapon",
        "meleeweapon",
        "gasweapon",
    ] {
        assert!(wt.adds_to(t), "{t}");
    }
    for t in ["weaponcamo", "sharedweaponsounds", "xmodel", "attachment", "characterweaponcustomsettings"] {
        assert!(!wt.adds_to(t), "{t}");
    }
}

#[test]
fn ap_ext_03_one_manifests_problems_leave_out_only_it() {
    let loaded = loader::load_all(&group("tolerance"));
    let d = &loaded.diagnostics;
    let ids: Vec<&str> = loaded.manifests.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["newer", "parts", "switchless", "weapon-tech"]);
    assert!(d.iter().any(|x| x.extension == "broken"
        && x.problem == Problem::Disabled
        && x.message.contains("isn't valid JSON (line")));
    assert!(said(d, "future").contains("apexSchema 2; this Apex reads apexSchema 1"));
    assert!(said(d, "unversioned").contains("has no apexSchema"));
    assert!(said(d, "notarget").contains("targets no asset type"));
    assert!(said(d, "badid").contains("isn't a plain name"));
    assert!(said(d, "weapon-tech").contains("same id as another extension"));
    assert!(d.iter().filter(|x| x.extension == "newer").all(|x| x.problem == Problem::Note));
    assert!(said(d, "newer").contains("'groups'") && said(d, "newer").contains("'unit'"));
    assert_eq!(loaded.manifests[0].notes.len(), 2);

    let parts = &loaded.manifests[1];
    let keys: Vec<&str> = parts.fields().map(|f| f.def.key.as_str()).collect();
    assert_eq!(keys, ["ptOk", "ptRule", "ptReads", "ptDamage"]);
    assert_eq!(d.iter().filter(|x| x.extension == "parts" && x.problem == Problem::Skipped).count(), 7);
    let rule = parts.fields().find(|f| f.def.key == "ptRule").unwrap();
    assert!(rule.rule.is_none());
    assert!(
        said(d, "parts").contains("ptRule's visibleWhen isn't valid")
            && said(d, "parts").contains("ptReads's visibleWhen reads ptNope")
    );
    assert!(!parts.fields().find(|f| f.def.key == "ptDamage").unwrap().def.has_range());
    assert!(said(d, "parts").contains("only one of min and max"));

    let switchless = &loaded.manifests[2];
    let s = &switchless.sections[0].fields[0].def;
    assert!(s.key == "slOn" && s.kind == PropertyKind::Toggle && s.default == "0" && s.category == "Model extras");
    assert_eq!(s.extension, "switchless");

    let none = loader::load_all(&group("no-such-folder"));
    assert!(
        none.manifests.is_empty() && none.diagnostics.is_empty(),
        "no extensions folder is no extensions, silently"
    );
}

#[test]
fn ap_ext_12_the_fixture_tables_kick_and_slot() {
    let wt = weapon_tech();
    let kick = wt.records().find(|r| r.def.key == "wtKick#").unwrap();
    assert_eq!(kick.base, "wtKick");
    assert_eq!(kick.max_rows, Some(24));
    let names: Vec<&str> = kick.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["ads", "gun", "bullet", "dir", "dev", "sMin", "sMax", "pitchScale"]);
    assert_eq!(kick.columns[0].def.kind, PropertyKind::Toggle);
    assert_eq!(kick.columns[1].def.choices, ["0", "1"]);
    assert!(kick.columns[2].def.is_integer);
    assert!(kick.columns[3..].iter().all(|c| c.def.kind == PropertyKind::Number && !c.def.has_range()));
    assert!(kick.columns.iter().all(|c| !c.optional && !c.named));

    let slot = wt.records().find(|r| r.def.key == "wtAdditiveSlot#").unwrap();
    assert!(slot.base == "wtAdditiveSlot" && slot.max_rows.is_none() && slot.columns.len() == 6);
    assert_eq!((slot.checks.len(), slot.unique.len()), (5, 2));
    assert_eq!(slot.columns[1].prefix, "slot:");
    assert!(slot.columns[2].def.kind == PropertyKind::AssetRef && slot.columns[2].def.ref_type == "xanim");
    assert!(slot.columns[3].optional && slot.columns[3].def.default == "1");
    assert!(slot.columns[5].named && slot.columns[5].prefix == "side:" && slot.columns[5].def.default == "right");
    assert_eq!(SCHEMA_VERSION, 1);
}

#[test]
fn ap_ext_13_a_bad_list_or_column_leaves_out_that_part() {
    let loaded = loader::load_all(&group("records"));
    let m = &loaded.manifests[0];
    let lists: Vec<&str> = m.records().map(|l| l.def.key.as_str()).collect();
    assert_eq!(lists, ["rcList#"]);
    let fields: Vec<&str> = m.fields().map(|f| f.def.key.as_str()).collect();
    assert_eq!(fields, ["rcFlat1", "rcOk", "rcB"]);
    let list = m.records().next().unwrap();
    let cols: Vec<&str> = list.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(cols, ["a", "d", "e"]);
    assert!(list.max_rows.is_none() && list.checks.len() == 1 && list.unique == [0]);
    let all: String =
        loaded.diagnostics.iter().map(|d| format!("{:?}: {}", d.problem, d.message)).collect::<Vec<_>>().join(" | ");
    for e in [
        "Note: rcList#: Apex doesn't know the member 'plot'",
        "Note: rcList#.a: Apex doesn't know the member 'unit'",
        "Note: rcList#'s max isn't a whole number above 0",
        "Skipped: rcList#.b's kind isn't one of number, toggle, choice, text, anim",
        "Skipped: rcList#.a is declared twice",
        "Skipped: rcList#.c is named but has no prefix",
        "Note: rcList#.e isn't optional but follows an optional column, so it is optional too.",
        "Skipped: a check of rcList# isn't valid",
        "Note: a check of rcList# reads zz, which isn't one of its columns",
        "needs a when rule and a message, so it was left out.",
        "Note: rcList#'s unique names \"nope\", which isn't one of its columns",
        "Skipped: a record list in A has no key, or one that isn't a key name ending in #",
        "Skipped: rcFlat#'s keys are also another field's or record list's",
        "Skipped: rcEmpty# has no usable positional column",
        "Skipped: rcList1#'s keys are also another field's or record list's",
        "Skipped: rcList7 is one of rcList#'s numbered keys",
        "Skipped: section B's records isn't a list",
    ] {
        assert!(all.contains(e), "unsaid: {e}");
    }
    assert!(!all.contains("reads rcList2"), "a rule may read a list's numbered key without a note");
}

#[test]
fn ap_ext_15_the_editor_pass_members_and_their_mistakes() {
    let wt = weapon_tech();
    assert_eq!(wt.title, "Weapon tech");
    assert_eq!(wt.off_notice.as_deref(), Some("Weapon tech is off for this weapon."));
    assert!(wt.notice.as_deref().unwrap().starts_with("The game doesn't read these yet."));
    let x = wt.export.as_ref().unwrap();
    assert_eq!(
        (x.format.as_str(), x.header.as_str(), x.command.as_str()),
        ("ini-section", "[weapon:{asset}]", "Copy as weapon_tech.cfg")
    );
    let folded: Vec<&str> = wt.sections.iter().filter(|s| s.collapsed_unless_set).map(|s| s.title.as_str()).collect();
    assert_eq!(folded, ["Ammo hide", "Hand IK"]);
    assert_eq!(wt.sections.iter().find(|s| s.title == "Hand IK").unwrap().notice.as_deref(), Some("Experimental."));
    let field = |k: &str| wt.fields().find(|f| f.def.key == k).unwrap();
    assert_eq!(field("wtSpringGunAds").parts.as_ref().unwrap().len(), 5);
    assert_eq!(field("wtSwayAdvFire").parts.as_ref().unwrap().len(), 5);
    assert_eq!(field("wtSource").def.label, "Recoil from");
    let shot = &field("wtEmptyLastShot").def;
    assert_eq!(shot.choices, ["auto", "iw", "hold"]);
    assert_eq!(shot.choice_labels.as_deref().unwrap(), ["Automatic", "As IW does", "hold"]);
    assert_eq!(shot.choice_label("IW"), "As IW does");
    assert_eq!(shot.choice_label("fast"), "custom: fast");
    assert!(field("wtIkHands").def.choice_labels.is_none());
    let kick = wt.records().find(|r| r.def.key == "wtKick#").unwrap();
    assert_eq!((kick.columns.len(), kick.display_columns().len()), (8, 7));
    assert_eq!(kick.display_columns()[0], DisplayColumn::Combine(0));
    let applies = &kick.combines[0];
    assert_eq!(applies.columns, [0, 1]);
    assert!(applies.def.label == "Applies to" && applies.def.kind == PropertyKind::Choice);
    assert_eq!(applies.def.choices, ["0,0", "0,1", "1,0", "1,1"]);
    assert_eq!(applies.def.choice_labels.as_deref().unwrap(), ["Hip view", "Hip gun", "ADS view", "ADS gun"]);
    assert_eq!(kick.display_columns()[1..], (2..8).map(DisplayColumn::Column).collect::<Vec<_>>()[..]);

    let pass = loader::load_all(&group("pass"));
    let m = &pass.manifests[0];
    assert!(m.title.is_empty() && m.off_notice.is_none() && m.export.is_none());
    assert!(!m.sections[0].collapsed_unless_set && m.sections[0].notice.is_none());
    let f = |k: &str| m.fields().find(|f| f.def.key == k).unwrap();
    assert!(f("psNum").parts.is_none() && f("psDup").parts.is_none() && f("psKind").parts.is_none());
    let ok = f("psOk").parts.as_ref().unwrap();
    assert!(ok[0].kind == PropertyKind::Toggle && ok[0].default.is_empty() && ok[1].kind == PropertyKind::Choice);
    assert_eq!(ok[1].choices, ["1"]);
    assert_eq!(ok[1].choice_labels.as_deref().unwrap(), ["One"]);
    assert_eq!(f("psChoice").def.choice_labels.as_deref().unwrap(), ["x", "Why"]);
    let row = m.records().next().unwrap();
    assert_eq!(row.combines.len(), 1);
    assert_eq!(row.combines[0].def.label, "Fine");
    assert_eq!(row.combines[0].def.choices, ["0,1", "1,1"]);
    let labels: Vec<&str> = row.display_columns().iter().map(|&c| row.display_def(c).label.as_str()).collect();
    assert_eq!(labels, ["Fine", "c"]);
}

#[test]
fn ap_ext_13_hidden_columns_and_after() {
    let loaded = loader::load_all(&group("grammar"));
    let grammar = loaded.manifests.iter().find(|m| m.id == "grammar").unwrap();
    let section = &grammar.sections[0];
    let rows = section.records.iter().find(|r| r.def.key == "grRow#").unwrap();
    assert!(rows.columns[2].hidden && rows.columns[2].def.default == "1");
    let labels: Vec<&str> = rows.display_columns().iter().map(|&c| rows.display_def(c).label.as_str()).collect();
    assert_eq!(labels, ["A", "B"]);
    let order: Vec<&str> = section.items().iter().map(Item::key).collect();
    assert_eq!(order, ["grOn", "grBefore", "grRow#", "grAfter", "grTail#"]);

    let badg = loaded.manifests.iter().find(|m| m.id == "badg").unwrap();
    let list = &badg.sections[0].records[0];
    let keys: Vec<&str> = list.display_columns().iter().map(|&c| list.display_def(c).key.as_str()).collect();
    assert_eq!(keys, ["a", "b"]);
    assert!(list.combines.is_empty());
    let notes = badg.notes.join(" | ");
    assert!(notes.contains("bgRow#.b is hidden but has no default to write, so it shows."));
    assert!(notes.contains("names \"c\", a hidden column, so its columns show as they are."));
    assert!(notes.contains(
        "bgRow#'s after names bgNope, which isn't a field of section B, so the table goes after its fields."
    ));
    assert!(matches!(badg.sections[0].items().last(), Some(Item::List(l)) if l.def.key == "bgRow#"));
}

#[test]
fn ap_ext_03_manifest_edges_repeats_huge_numbers_and_size() {
    let loaded = loader::load_all(&group("edges"));
    let second = loaded.manifests.iter().find(|m| m.id == "second").unwrap();
    let d = &loaded.diagnostics;
    assert_eq!(d.iter().filter(|x| x.message.contains("'id' more than once")).count(), 1);
    assert_eq!(d.iter().filter(|x| x.message.contains("'default' more than once")).count(), 1);
    assert_eq!(second.fields().find(|f| f.def.key == "edgeTwice").unwrap().def.default, "2");
    assert_eq!(second.fields().find(|f| f.def.key == "edgeHuge").unwrap().def.default, "");
    assert!(d.iter().any(|x| x.message.contains("edgeHuge") && x.message.contains("default")));

    // A megabyte of record lists: read in linear time, not by comparing every list with every other.
    let mut lists = String::new();
    let mut count = 0;
    while lists.len() < 900_000 {
        if count > 0 {
            lists.push(',');
        }
        lists.push_str(&format!(r#"{{"key":"r{count}x#","columns":[{{"name":"c","kind":"text"}}]}}"#));
        count += 1;
    }
    let json = format!(
        r#"{{ "apexSchema": 1, "id": "recs", "version": "1", "targets": ["weapon"], "sections": [ {{ "title": "T", "records": [{lists}] }} ] }}"#
    );
    let clock = Instant::now();
    let (m, _) = load_one(&json);
    let ms = clock.elapsed().as_millis();
    assert_eq!(m.unwrap().sections[0].records.len(), count);
    assert!(ms < 1000, "{count} lists took {ms} ms");
}

#[test]
fn ap_ext_03_a_flood_of_notes_lists_a_hundred_and_how_many_more() {
    let unknown: Vec<String> =
        (0..300).map(|i| format!(r#"{{ "key": "flood{i}", "kind": "text", "zz": 1 }}"#)).collect();
    let bad: Vec<String> = (0..300).map(|i| format!(r#"{{ "key": "bad{i}", "kind": "nope" }}"#)).collect();
    let json = format!(
        r#"{{ "apexSchema": 1, "id": "flood", "version": "1", "targets": ["weapon"], "sections": [ {{ "title": "Flood", "fields": [{},{}] }} ] }}"#,
        unknown.join(","),
        bad.join(",")
    );
    let (m, d) = load_named("flood", &json);
    let m = m.unwrap();
    let tip = ap_ext::asset::extension_tip(&m, "a.gdtx");
    assert!(tip.lines().count() < 110 && tip.trim_end().ends_with("…and 500 more."), "{tip}");
    let notices = ap_ext::registry::startup_notices(&d);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].text, "Apex left out 300 parts of the flood extension. Hover for what and why.");
    let detail = notices[0].detail.as_deref().unwrap();
    assert_eq!(detail.split("\r\n").count(), 41);
    assert!(detail.trim_end().ends_with("…and 260 more."));
}

#[test]
fn ap_ext_18_shown_text_has_no_control_or_direction_characters() {
    let loaded = loader::load_all(&group("edges"));
    let q = loaded.manifests.iter().find(|m| m.id == "question").unwrap();
    let clean = |s: &str, lines: bool| !s.chars().any(|c| ap_ext::text::hidden(c, lines));
    assert!(q.version.chars().count() <= 32 && clean(&q.version, false) && q.version.starts_with("1)"));
    assert_eq!(
        loaded.diagnostics.iter().filter(|d| d.extension == "question" && d.message.contains("version")).count(),
        1
    );
    assert_eq!(q.sections[0].title, "Fixture");
    let gain = &q.sections[0].fields[0].def;
    assert_eq!(gain.label, "Gain");
    assert_eq!(gain.description, "line one\nlinetwo");
}

#[test]
fn ap_ext_08_consumer_members_and_their_mistakes() {
    let loaded = loader::load_all(&group("members"));
    let m = |id: &str| loaded.manifests.iter().find(|m| m.id == id).unwrap();
    let good = m("c-good").consumer.as_ref().unwrap();
    assert_eq!((good.file.as_str(), good.contains.as_str()), ("bin/hook.dll", "generated:apex-gdtx"));
    assert!(said(&loaded.diagnostics, "c-good").is_empty());
    assert!(m("c-none").consumer.is_none());
    for id in ["c-five", "c-abs", "c-up", "c-stream", "c-dot", "c-nocontains", "c-empty", "c-accent", "c-long"] {
        assert!(m(id).consumer.is_none() && m(id).sections.len() == 1, "{id}");
        assert!(!said(&loaded.diagnostics, id).is_empty(), "{id}");
    }
    assert!(m("c-extra").consumer.is_some());
    assert!(said(&loaded.diagnostics, "c-extra").contains("doesn't know the consumer member 'activeIn'"));
}

#[test]
fn ap_ext_fix_a_manifest_with_a_byte_order_mark_loads() {
    let loaded = loader::load_all(&group("edges"));
    let bom = loaded.manifests.iter().find(|m| m.id == "bom").expect("0.4.4 left it out as invalid JSON (line 1)");
    assert_eq!(bom.fields().next().unwrap().def.key, "bmA");
    assert!(!loaded.diagnostics.iter().any(|d| d.extension == "bom"));
}

#[test]
fn ap_ext_fix_an_id_or_key_with_a_trailing_line_break_is_refused() {
    // 0.4.4's patterns ended in `$`, which .NET also matches before a final line break.
    let (m, d) = load_one(r#"{ "apexSchema": 1, "id": "weapon-tech\n", "targets": ["weapon"], "sections": [] }"#);
    assert!(m.is_none() && d.iter().any(|x| x.message.contains("isn't a plain name")));
    let (m, d) = load_one(
        r#"{ "apexSchema": 1, "id": "k", "version": "1", "targets": ["weapon"], "sections": [ { "title": "S", "fields": [ { "key": "wtA\n", "kind": "text" }, { "key": "wtB", "kind": "text" } ], "records": [ { "key": "wtC\n#", "columns": [ { "name": "a", "kind": "text" } ] } ] } ] }"#,
    );
    let m = m.unwrap();
    assert_eq!(m.fields().map(|f| f.def.key.as_str()).collect::<Vec<_>>(), ["wtB"]);
    assert_eq!(m.records().count(), 0);
    assert_eq!(d.iter().filter(|x| x.problem == Problem::Skipped).count(), 2);
}

#[test]
fn ap_ext_fix_a_rule_reading_the_added_switch_is_not_noted() {
    // 0.4.4 noted "section R's visibleWhen reads rdOn, which isn't one of its fields, so it reads as empty": false, the
    // switch Apex adds for an enabledBy key with no field of its own is a field, and the rule reads its value.
    let loaded = loader::load_all(&group("edges"));
    let reads = loaded.manifests.iter().find(|m| m.id == "reads").unwrap();
    assert_eq!(reads.sections[0].fields[0].def.key, "rdOn");
    let said = said(&loaded.diagnostics, "reads");
    assert!(!said.contains("reads rdOn"), "{said}");
    assert!(said.contains("section R's visibleWhen reads rdNope, which isn't one of its fields"));
}

#[test]
fn ap_ext_01_a_manifest_of_exactly_a_megabyte_loads_and_one_byte_more_is_left_out() {
    let base = r#"{ "apexSchema": 1, "id": "big", "version": "1", "targets": ["weapon"], "sections": [] }"#;
    let padded = |n: usize| format!("{base}{}", " ".repeat(n - base.len()));
    let (ok, _) = load_named("big", &padded(1 << 20));
    assert!(ok.is_some(), "a manifest of exactly 1 MB loads");
    let (none, d) = load_named("big", &padded((1 << 20) + 1));
    assert!(none.is_none(), "a manifest over 1 MB is refused");
    assert!(said(&d, "big").contains("over 1 MB"), "{}", said(&d, "big"));
}
