//! The synthetic deffiles under `tests/fixtures` through the whole pipeline. The goldens under `tests/golden` were
//! written by the C# (`GdfSchemaLoader`, `GdfRuntime.EvaluateOverlay`/`Arrange`/`RunButton`, `DeffileDefaults`) over
//! these same files, so every comparison here is against the code being ported. The named checks port the
//! deffile-level parts of Apex.Shots' FieldChecks, LineChecks, KeyGridChecks and ButtonChecks.

#![allow(clippy::panic, reason = "a test fails by panicking")]
#![allow(clippy::expect_used, clippy::unwrap_used, reason = "test helpers: a failed expect is a failed test")]

mod common;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use ap_gdf::buttons::{ButtonRequest, DeffileButton, DeffileButtonRun, ValueOf};
use ap_gdf::{AssetSchema, CiMap, GdfRuntime, Loaded, PropertyFileKind, PropertyKind, PropertyTextEditor, load_all};
use common::{Services, diff, dump, dump_buttons, dump_defaults, dump_overlays, fixtures};

fn load() -> (Loaded, Vec<String>) {
    let mut warnings = Vec::new();
    let loaded = load_all(&fixtures(), None, &mut |w| warnings.push(w.to_owned()));
    (loaded, warnings)
}

fn golden(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden").join(name);
    #[allow(clippy::disallowed_methods, reason = "the test reads its golden file")]
    let text = std::fs::read_to_string(path);
    text.unwrap_or_else(|e| panic!("golden {name}: {e}"))
}

fn schema<'a>(loaded: &'a Loaded, name: &str) -> &'a Arc<AssetSchema> {
    loaded.schemas.get(name).unwrap_or_else(|| panic!("{name} loads"))
}

fn runtime(loaded: &Loaded) -> GdfRuntime {
    let rt = GdfRuntime::new(None);
    loaded.register_all(&rt);
    rt
}

// ── Against the C# goldens ────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn schemas_and_warnings_match_the_csharp() {
    let (loaded, warnings) = load();
    let d = diff(&golden("schemas.txt"), &dump(&loaded, &warnings));
    assert!(d.is_empty(), "{}", d.join("\n"));
}

#[test]
fn overlays_and_arranged_forms_match_the_csharp() {
    let (loaded, _) = load();
    let (got, count) = dump_overlays(&runtime(&loaded), &loaded);
    let d = diff(&golden("overlays.txt"), &got);
    assert!(d.is_empty(), "{}", d.join("\n"));
    // broken_runtime's run fails both times: no overlay, so nothing is hidden.
    assert_eq!(count, 14);
}

#[test]
fn button_runs_match_the_csharp() {
    let (loaded, _) = load();
    // Recurse (2^40 calls) is the only run that reaches this; the C# stopped it with its five-second clock.
    let (got, clicks) = dump_buttons(&runtime(&loaded), &loaded, 200_000);
    let d = diff(&golden("buttons.txt"), &got);
    assert!(d.is_empty(), "{}", d.join("\n"));
    assert_eq!(clicks, 10);
}

#[test]
fn scraped_defaults_match_the_csharp() {
    let (got, files) = dump_defaults(&fixtures());
    let d = diff(&golden("defaults.txt"), &got);
    assert!(d.is_empty(), "{}", d.join("\n"));
    assert_eq!(files, 10);
}

// ── Loading ───────────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn loader_skips_backups_and_reports_problems() {
    let (loaded, warnings) = load();
    let mut names: Vec<&str> = loaded.schemas.keys().collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["apextest", "broken_runtime", "crlf_bom", "fieldtest", "gridtest", "linetest", "parse_error", "showcase"]
    );
    let mut w = warnings.clone();
    w.sort();
    assert_eq!(
        w,
        [
            "broken_runtime: runtime error in GenerateUI: length ('-1') must be a non-negative value. (Parameter 'length')\r\nActual value was -1.",
            "nogen: no GenerateUI",
            "parse error in parse_error.awi: Unexpected token ';' (line 6)",
        ]
    );
    // A failed run keeps what it recorded; a parse error keeps the declarations before it.
    assert_eq!(schema(&loaded, "broken_runtime").properties.len(), 2);
    assert!(schema(&loaded, "parse_error").find("kept").is_some());
    // A BOM and CRLF are read through; a heredoc keeps its line break.
    let crlf = schema(&loaded, "crlf_bom");
    assert_eq!(crlf.find("café").map(|p| p.default.as_str()), Some("crème"));
    assert_eq!(crlf.find("café").map(|p| p.description.as_str()), Some("first line\r\nsecond line"));
}

#[test]
fn showcase_maps_every_rule() {
    let (loaded, _) = load();
    let s = schema(&loaded, "showcase");
    let p = |k: &str| s.find(k).unwrap_or_else(|| panic!("{k} is in the schema"));
    // Dead duplicates (case-insensitively), labels, button groups and SetSave(false) entries are skipped.
    assert_eq!(s.properties.iter().filter(|x| x.key.eq_ignore_ascii_case("firetime")).count(), 1);
    assert!(s.find("intro").is_none() && s.find("tools").is_none() && s.find("notSaved").is_none());
    // Kinds, steps and labels.
    assert_eq!((p("fireTime").label.as_str(), p("fireTime").step), ("Fire Time", 0.01));
    assert_eq!(p("spread").step, 0.1);
    assert_eq!(p("bigRange").step, 2.5);
    assert!(p("count").is_integer && p("count").label == "Count");
    assert_eq!((p("enabled").kind, p("enabled").default.as_str()), (PropertyKind::Toggle, "1"));
    assert_eq!(p("blendMode").choices, ["Replace", "add", "screen", "Multiply"]);
    assert_eq!(
        p("blendMode").choice_labels.as_deref(),
        Some(&["Replace".to_owned(), "Add".into(), "Screen Blend".into(), "Multiply".into()][..])
    );
    assert_eq!(p("blendMode").default, "add");
    assert_eq!(p("surfaceType").choices, ["concrete", "<error>", "dirt"]);
    assert_eq!(p("generated").choices, ["opt0", "opt1", "opt2"]);
    assert_eq!((p("fx").kind, p("fx").ref_type.as_str()), (PropertyKind::AssetRef, "fx"));
    // Files and tailored editors.
    assert_eq!(p("anim").file_kind, PropertyFileKind::Anim);
    assert_eq!(p("anim2").file_kind, PropertyFileKind::Anim);
    assert_eq!((p("model").file_kind, p("model").relative_root.as_str()), (PropertyFileKind::Model, "model_export/"));
    assert_eq!(p("image").file_kind, PropertyFileKind::Texture);
    assert_eq!(p("hideTags").model_keys, ["gunModel", "worldModel", "attachViewModel1", "attachWorldModel1"]);
    assert_eq!(p("Comments").text_editor, PropertyTextEditor::Plain);
    assert_eq!(p("tag").model_keys, ["gunModel", "worldModel"]);
    // Vectors: components labelled from the key without a title; an empty component name is skipped.
    assert_eq!(p("colorA").label, "Color A W");
    assert_eq!(p("colorA").default, "0");
    assert_eq!(p("colorG").vector_key.as_deref(), Some("colorR"));
    assert_eq!(p("uvX").label, "Uv X U");
    // Includes (twice, and a cycle back to the deffile) merged once; globals and helpers from the header work.
    assert_eq!(p("counter").default, "2");
    // ShowEntry files a hidden entry under the current section and shows it.
    assert_eq!((p("hidden").category.as_str(), p("hidden").default_visible), ("Late", true));
    assert_eq!(p("assetName").default, "default");
    let sections: Vec<&str> = s.properties.iter().map(|x| x.category.as_str()).fold(Vec::new(), |mut v, c| {
        if v.last() != Some(&c) {
            v.push(c);
        }
        v
    });
    assert_eq!(sections, ["Main", "Files", "Vectors", "Advanced", "Late"]);
}

#[test]
fn showcase_overlay_follows_the_asset() {
    let (loaded, _) = load();
    let rt = runtime(&loaded);
    let s = schema(&loaded, "showcase");
    let mut seed = CiMap::new();
    seed.insert("enabled", "0".to_owned());
    let seed = Arc::new(seed);
    let Some(o) = rt.evaluate_overlay("showcase", "my_asset", &seed, s, false) else { panic!("an overlay") };
    let rule = |k: &str| o.rules.get(k).unwrap_or_else(|| panic!("a rule for {k}"));
    assert!(!rule("advancedValue").visible, "an entry the run didn't add is hidden");
    assert!(!rule("spread").enabled);
    assert!(rule("fireTime").visible && rule("fireTime").enabled);
    assert!(!rule("notSaved").visible, "SetSave(false) hides");
    assert!(o.affected_by("ENABLED") && o.affected_by("spread") && !o.affected_by("fx"));
    assert_eq!(o.buttons.len(), 1);
    // The same reads (and, since the script asked, the same name) reuse the overlay; another name doesn't.
    let again = rt.evaluate_overlay("showcase", "my_asset", &seed, s, false);
    assert!(again.as_ref().is_some_and(|a| Arc::ptr_eq(a, &o)));
    let other = rt.evaluate_overlay("showcase", "other_asset", &seed, s, false);
    assert!(other.as_ref().is_some_and(|a| !Arc::ptr_eq(a, &o)));
    // An unknown type has no overlay.
    assert!(rt.evaluate_overlay("nope", "x", &seed, s, false).is_none());
    // Enablers: setting `enabled` to 1 enables spread.
    let found = rt.find_enablers(
        "showcase",
        "my_asset",
        &seed,
        &["spread".to_owned()],
        &[("count".to_owned(), vec!["4".to_owned()]), ("enabled".to_owned(), vec!["1".to_owned()])],
        &|| false,
    );
    assert_eq!(found.get("SPREAD"), Some(&("enabled".to_owned(), "1".to_owned())));
}

// ── Apex.Shots FieldChecks, LineChecks, KeyGridChecks ─────────────────────────────────────────────────────────────

#[test]
fn shots_field_checks() {
    let (loaded, _) = load();
    let s = schema(&loaded, "fieldtest");
    let labels: Vec<&str> = s.properties.iter().filter(|p| p.category == "Vectors").map(|p| p.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "View Model Offset Position Forward",
            "View Model Offset Position Right",
            "View Model Offset Position Up",
            "View Model Offset Angles Pitch",
            "View Model Offset Angles Yaw",
            "View Model Offset Angles Roll",
            "Spread X",
            "Spread Y",
        ]
    );
    let p = |k: &str| s.find(k).unwrap_or_else(|| panic!("{k}"));
    assert!(
        p("startColor").text_editor == PropertyTextEditor::Color
            && p("startColor").show_alpha
            && p("startColor").default == "1 1 1 1"
    );
    assert!(p("fogcolor").text_editor == PropertyTextEditor::Color && !p("fogcolor").show_alpha);
    assert_eq!(p("aiVsAiAccuracyGraph").text_editor, PropertyTextEditor::FileList);
    assert_eq!(p("aiVsAiAccuracyGraph").relative_root, "share/raw/accuracy/aivsai/");
    assert!(
        p("attachViewModelTag1").text_editor == PropertyTextEditor::Bone
            && p("attachViewModelTag1").model_keys == ["gunModel"]
    );
    assert_eq!(p("collisionMap").file_kind, PropertyFileKind::Path);
    assert_eq!(p("collisionMap").file_filter, "Collision Map Files (*.map)");
}

#[test]
fn shots_line_checks() {
    let (loaded, _) = load();
    let s = schema(&loaded, "linetest");
    let p = |k: &str| s.find(k).unwrap_or_else(|| panic!("{k}"));
    assert!(
        p("hideTags").text_editor == PropertyTextEditor::Lines
            && p("hideTags").model_keys.first().map(String::as_str) == Some("gunModel")
    );
    assert_eq!(p("materials").text_editor, PropertyTextEditor::Lines);
    assert_eq!(p("skinOverride").text_editor, PropertyTextEditor::Lines);
    assert_ne!(p("comments").text_editor, PropertyTextEditor::Lines);
}

#[test]
fn shots_grid_deffile_parses() {
    let (loaded, _) = load();
    let s = schema(&loaded, "gridtest");
    assert_eq!(s.properties.len(), 17);
    assert_eq!(s.find("armorHeavyBodyFatal").map(|p| p.label.as_str()), Some("Armor Heavy Body Fatal"));
}

// ── Apex.Shots ButtonChecks (the deffile side of each check) ──────────────────────────────────────────────────────

struct Clicker {
    rt: GdfRuntime,
    schema: Arc<AssetSchema>,
    services: Rc<Services>,
}

impl Clicker {
    fn new() -> Clicker {
        let (loaded, _) = load();
        let rt = runtime(&loaded);
        Clicker { rt, schema: schema(&loaded, "apextest").clone(), services: Rc::new(Services::default()) }
    }

    fn button(&self, label: &str) -> DeffileButton {
        let o = self.rt.evaluate_overlay("apextest", "apextest_one", &Arc::new(CiMap::new()), &self.schema, false);
        let groups = o.map(|o| o.buttons.clone()).unwrap_or_default();
        groups
            .iter()
            .flat_map(|g| g.buttons.iter())
            .find(|b| b.label == label)
            .cloned()
            .unwrap_or_else(|| panic!("{label}"))
    }

    /// Clicks `label` with the asset's speed and notes as given; `overdue` after that many polls.
    fn click(&self, label: &str, speed: &str, polls_allowed: u64) -> DeffileButtonRun {
        let values: CiMap<String> = [("speed", speed.to_owned()), ("notes", "hello".to_owned())].into_iter().collect();
        let values = Arc::new(values);
        let v = values.clone();
        let value_of: ValueOf = Rc::new(move |k: &str| v.get(k).cloned().unwrap_or_default());
        let polls = Cell::new(0u64);
        let overdue = || {
            polls.set(polls.get() + 1);
            polls.get() > polls_allowed
        };
        let button = self.button(label);
        self.services.messages.borrow_mut().clear();
        let req = ButtonRequest {
            asset_name: "apextest_one",
            values,
            value_of: value_of.clone(),
            inherited_of: Rc::new(|k: &str| if k == "speed" { "1".to_owned() } else { String::new() }),
            button: &button,
            services: self.services.clone(),
            techsets: None,
            overdue: Some(&overdue),
        };
        self.rt.run_button("apextest", req).unwrap_or_else(|| panic!("apextest has a program"))
    }
}

#[test]
fn shots_button_question_and_message() {
    let c = Clicker::new();
    let o = c.rt.evaluate_overlay("apextest", "apextest_one", &Arc::new(CiMap::new()), &c.schema, false);
    let o = o.unwrap_or_else(|| panic!("an overlay"));
    let reset = &o.buttons[0];
    // "question: one group added twice keeps both buttons", sitting above the next property in its section.
    assert_eq!(reset.buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), ["To 5", "Say"]);
    assert_eq!((reset.title.as_str(), reset.anchor_key.as_deref()), ("Reset", Some("notes")));
    assert_eq!((o.buttons[1].anchor_key.as_deref(), o.buttons[1].next_key.as_deref()), (None, None));

    let r = c.click("To 5", "1", u64::MAX);
    assert_eq!(*c.services.messages.borrow(), ["YESNO:Reset the speed to 5?"]);
    assert_eq!(r.written.get("speed").map(String::as_str), Some("5"));
    let r = c.click("Say", "5", u64::MAX);
    assert_eq!(*c.services.messages.borrow(), ["OK:Speed is 5."]);
    assert!(r.written.is_empty() && r.read.contains("speed") && r.error.is_none());
}

#[test]
fn shots_button_clear_specified() {
    let c = Clicker::new();
    let r = c.click("Clear notes", "7", u64::MAX);
    assert!(r.cleared.contains("notes") && r.written.is_empty());
    let r = c.click("Speed to default", "7", u64::MAX);
    assert!(r.cleared.contains("speed") && r.written.get("speed").map(String::as_str) == Some("1"));
    let r = c.click("Speed to 9", "7", u64::MAX);
    assert_eq!(r.written.get("speed").map(String::as_str), Some("9"));
}

#[test]
fn shots_button_runaways_stop() {
    let c = Clicker::new();
    let r = c.click("Spin", "7", 3);
    assert_eq!(r.error.as_deref(), Some("the script ran past its time limit"));
    assert!(r.written.is_empty(), "nothing the run didn't finish is applied: {:?}", r.written);
    let r = c.click("Nag", "7", u64::MAX);
    assert_eq!(c.services.messages.borrow().len(), 100);
    assert_eq!(c.services.messages.borrow()[0], "OK:Nag 0.");
    assert_eq!(r.written.get("speed").map(String::as_str), Some("60"));
    let r = c.click("Huge", "7", u64::MAX);
    assert!(r.error.as_deref().is_some_and(|e| e.contains("16M characters")), "{:?}", r.error);
    assert!(r.written.is_empty());
    let r = c.click("Recurse", "7", 1_000);
    assert!(r.error.as_deref().is_some_and(|e| e.contains("time limit")), "{:?}", r.error);
    assert!(r.written.is_empty());
}

/// The types are built side by side; the result and the warnings are as if one after another.
#[test]
fn the_fixture_types_load_the_same_on_one_thread_and_on_many() {
    let source = common::fixtures();
    let run = |threads: usize| {
        let mut warnings = Vec::new();
        let loaded = ap_gdf::loader::load_all_on(threads, &source, None, &mut |w| warnings.push(w.to_owned()));
        (common::stable_dump(&loaded), warnings)
    };
    let (one, one_warned) = run(1);
    assert!(one == run(1).0, "the dump itself is stable");
    assert!(!one.is_empty());
    for _ in 0..8 {
        let (many, many_warned) = run(8);
        assert!(one == many, "the schemas and programs differ");
        assert_eq!(one_warned, many_warned);
    }
}
