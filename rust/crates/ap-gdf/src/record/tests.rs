use std::rc::Rc;
use std::sync::Arc;

use super::*;
use crate::ast::Program;
use crate::interp;
use crate::parse::parse_source;
use crate::techset::TechsetdefLibrary;
use crate::techset::fake::{FakeLibrary, tweak};

fn program(body: &str) -> Program {
    let mut p = Program::default();
    parse_source(&format!("void GenerateUI( asset Asset ) {{ {body} }}"), &mut p).unwrap();
    p
}

fn record(host: RecordingAsset, body: &str) -> (Recording, Vec<String>) {
    let host = Rc::new(host);
    let mut warnings = Vec::new();
    interp::run(&program(body), "GenerateUI", host.clone(), &mut |w| warnings.push(w.to_owned()));
    (host.take_recording(), warnings)
}

fn seed(pairs: &[(&str, &str)]) -> Arc<CiMap<String>> {
    Arc::new(pairs.iter().map(|(k, v)| (*k, (*v).to_owned())).collect())
}

fn entry<'a>(rec: &'a Recording, name: &str) -> &'a RecordedEntry {
    rec.entries().find(|e| e.names.iter().any(|n| n == name)).unwrap()
}

#[test]
fn first_registration_wins_and_duplicates_are_dead() {
    let (rec, w) = record(
        RecordingAsset::new(None),
        "Asset.AddEntry_Float( \"speed\", 1 ).SetTitle( \"First\" ); \
         Asset.AddEntry_String( \"SPEED\", \"x\" ).SetTitle( \"Second\" ); \
         Asset.AddEntry_Vector2( \"a\", \"speed\", 1, 2 );",
    );
    assert!(w.is_empty());
    assert_eq!(rec.entries().count(), 2);
    assert_eq!(entry(&rec, "speed").title.as_deref(), Some("First"));
    assert_eq!(rec.arena.iter().filter(|e| e.dead).count(), 1);
    // A vector's second name already taken stays mapped to the first entry.
    assert_eq!(rec.by_name.get("speed"), Some(&0));
}

#[test]
fn sections_rank_by_first_use_and_show_entry_refiles() {
    let (rec, _) = record(
        RecordingAsset::new(None),
        "Asset.BeginCategory( \"B.Sub\" ); Asset.AddEntry_String( \"x\", \"\" ).Show( false ); \
         Asset.BeginCategory( \"A\" ); Asset.AddEntry_String( \"y\", \"\" ); \
         Asset.BeginCategory( \"C:\" ); Asset.ShowEntry( \"x\" ); Asset.ShowEntry( \"missing\" );",
    );
    let x = entry(&rec, "x");
    assert_eq!((x.category.as_str(), x.subgroup.as_str(), x.visible, x.placed), ("C", "", true, true));
    // Section ranks: B (0), A (1), C (2); x keeps its registration order within C.
    assert!(rec.sort_key(x) > rec.sort_key(entry(&rec, "y")));
    assert_eq!(rec.section_rank.get("B"), Some(&0));
}

#[test]
fn seeded_values_answer_queries_and_beat_set_default_value() {
    let host = RecordingAsset::seeded("my_asset", seed(&[("mode", "b"), ("early", "saved")]), None);
    let (rec, _) = record(
        host,
        "string e = Asset.GetEntryValue( \"early\" ); \
         Asset.AddEntry_Combo( \"mode\", \"a|b\" ).SetDefaultValue( \"a\" ); \
         Asset.AddEntry_String( \"seen\", e ); \
         Asset.AddEntry_String( \"name\", Asset.GetName() ); \
         Asset.AddEntry_String( \"untouched\", \"d\" ).SetDefaultValue( \"z\" ); \
         Asset.AddEntry_String( \"mirror\", Asset.GetEntryControl( \"mode\" ).GetValue() );",
    );
    assert_eq!(entry(&rec, "mode").value, Scalar::str("b"));
    assert!(entry(&rec, "mode").seeded && entry(&rec, "mode").value_read);
    assert_eq!(entry(&rec, "seen").value, Scalar::str("saved"));
    assert_eq!(entry(&rec, "name").value, Scalar::str("my_asset"));
    assert_eq!(entry(&rec, "untouched").value, Scalar::str("z"));
    assert_eq!(entry(&rec, "mirror").value, Scalar::str("b"));
    assert!(rec.name_read);
    assert!(rec.unregistered_reads.contains("EARLY"));
    assert!(rec.queried_names.contains("early") && rec.queried_names.contains("mode"));
}

#[test]
fn controls_and_variables() {
    let (rec, _) = record(
        RecordingAsset::new(None),
        "entryControl c = Asset.AddEntry_Int( \"n\", 2, 0, 10 ); c.SetStep( 2 ).Enable( false ).SetToolTip( \"tip\" ); \
         Asset.GetEntryVariable( \"n\" ).SetInt( c.GetInt() + 5 ); \
         Asset.GetEntryVariable( \"n\" ).Show( false ); \
         Asset.AddEntry_String( \"t\", c.GetToolTip() + Asset.GetEntryControl( \"nothing\" ).GetTitle() + \"!\" ); \
         Asset.GetEntryVariable( \"ghost\" ).SetValue( \"x\" ); \
         Asset.AddEntry_String( \"g\", Asset.GetEntryVariable( \"ghost\" ).GetValue() + \"|\" ); \
         Asset.AddEntry_CheckBox( \"b\", \"false\" ).SetBool( 1 ); \
         Asset.AddEntry_Color( \"col\", 1, 0.5 ).SetLabels( \"R\", 2 );",
    );
    let n = entry(&rec, "n");
    assert_eq!((n.step, n.step_set, n.enabled, n.visible), (2.0, true, false, false));
    assert_eq!(n.value, Scalar::Int(7));
    assert!(n.has_range);
    assert_eq!(entry(&rec, "t").value, Scalar::str("tip!"));
    // A variable over no entry holds its own value only while it lives: a new handle starts empty.
    assert_eq!(entry(&rec, "g").value, Scalar::str("|"));
    assert_eq!(entry(&rec, "b").value, Scalar::Bool(true));
    assert_eq!(entry(&rec, "b").defaults, [Scalar::Bool(false)]);
    assert_eq!(entry(&rec, "col").value, Scalar::str("1 0.5 0 1"));
    assert_eq!(entry(&rec, "col").labels.as_deref(), Some(&["R".to_owned(), "2".to_owned()][..]));
}

#[test]
fn button_groups_collect_buttons_across_adds() {
    let (rec, _) = record(
        RecordingAsset::new(None),
        "Asset.AddEntry_ButtonGroup( \"g\" ).AddButton( \"A\", \"\", \"void A()\", \"1\" ).AddButton( \"short\", \"\" ); \
         Asset.AddEntry_ButtonGroup( \"G\" ).AddButton( \"B\", \"\", \"void B()\" ); \
         Asset.AddEntry_String( \"s\", \"\" ).AddButton( \"C\", \"\", \"void C()\", \"\" );",
    );
    let g = entry(&rec, "g");
    let labels: Vec<&str> = g.buttons.iter().flatten().map(|b| b.label.as_str()).collect();
    assert_eq!(labels, ["A", "B"]);
    assert_eq!(g.buttons.as_ref().unwrap()[1].param, "");
    assert!(entry(&rec, "s").buttons.is_none());
}

fn library() -> Arc<dyn TechsetdefLibrary> {
    let mut gloss =
        tweak("glossRange", "Specular.Gloss", Some("Gloss Range"), 2.0, &["glossRangeMin", "glossRangeMax"]);
    gloss.defaults = vec!["0".into(), "1".into()];
    let mut blur = tweak("blurRadius", "Effects", Some("Blur Radius"), 1.0, &["cg00_x"]);
    blur.range = Some(crate::techset::TweakRange { min: 0.0, max: 8.0, step: 0.5 });
    let mut pair = tweak("pair", "Effects", Some("Pair"), 3.0, &["cg00_y", "cg00_z"]);
    pair.defaults = vec!["1".into(), "2".into()];
    let color = tweak("colorMap", "Maps", Some("Color Map"), 0.0, &["colorMap"]);
    Arc::new(FakeLibrary {
        types: vec![("lit", "Geometry"), ("unlit", "Geometry"), ("2d", "2d")],
        tweaks: vec![("lit", color.clone()), ("lit", blur.clone()), ("lit", gloss.clone()), ("lit", pair)],
        union: vec![("colorMap".into(), color), ("cg00_x".into(), blur), ("glossRangeMin".into(), gloss)],
    })
}

const MATERIAL: &str = "Asset.BeginCategory( \"Material\" ); \
    string types = Asset.GetTechsetdefTypes( \"Geometry\" ); \
    Asset.AddEntry_Combo( \"materialType\", types ); \
    Asset.AddEntry_Combo( \"copy\", types + \"\" ); \
    Asset.AddEntry_Combo( \"categories\", Asset.GetTechsetdefCategories() ); \
    Asset.AddEntry_Texture( \"colorMap\", \"\" ).Show( false ); \
    Asset.AddEntry_Vector2( \"glossRangeMin\", \"glossRangeMax\", 0, 1 ).Show( false ); \
    Asset.AddEntry_Vector4( \"cg00_x\", \"cg00_y\", \"cg00_z\", \"cg00_w\", 0, 0, 0, 0 ).Show( false ); \
    if ( Asset.IsTechsetdefMaterial( Asset.GetEntryValue( \"materialType\" ) ) ) \
        Asset.AddTechsetdefMaterialEntries( \"Material\", Asset.GetEntryValue( \"materialType\" ) );";

#[test]
fn techsetdef_calls_in_the_schema_run() {
    let (rec, w) = record(RecordingAsset::new(Some(library())), MATERIAL);
    assert!(w.is_empty(), "{w:?}");
    let ty = entry(&rec, "materialType");
    assert_eq!(ty.combo_options, "lit | unlit");
    assert!(ty.options_per_asset, "options handed out by GetTechsetdefTypes are per asset");
    assert!(!entry(&rec, "copy").options_per_asset, "a copy of them is a different string");
    assert_eq!(entry(&rec, "categories").combo_options, "2d | Geometry");
    // The schema run files each union field under the open category, in union order, hidden, titled.
    let color = entry(&rec, "colorMap");
    assert_eq!((color.category.as_str(), color.visible, color.placed), ("Material", false, true));
    assert_eq!(color.title.as_deref(), Some("Color Map"));
    assert!(rec.tweaked.is_empty(), "the schema run never splits components");
    assert_eq!(entry(&rec, "cg00_x").title, None, "one type's title for a component isn't the vector's");
    assert_eq!(entry(&rec, "glossRangeMin").title.as_deref(), Some("Gloss Range"), "a tweak over all of it is");
}

#[test]
fn techsetdef_calls_for_a_material_type() {
    let host = RecordingAsset::seeded("m", seed(&[("materialType", "lit")]), Some(library()));
    let (rec, w) = record(host, MATERIAL);
    assert!(w.is_empty(), "{w:?}");
    let at = |key: &str| rec.tweak_layout(key).unwrap();
    let row = |key: &str| at(key).tweak.and_then(|c| c.vector_key);
    assert_eq!((at("colorMap").category.as_str(), row("colorMap")), ("Maps", None));
    assert!(entry(&rec, "colorMap").visible);
    let gloss = at("glossRangeMax");
    assert_eq!((gloss.category.as_str(), gloss.subgroup.as_str()), ("Specular", "Gloss"));
    assert_eq!(gloss.title.as_deref(), Some("Gloss Range Y"));
    assert_eq!(row("glossRangeMin"), row("glossRangeMax"));
    // A tweak over one component of a vector makes it a row of its own, with the tweak's range.
    let blur = at("cg00_x");
    assert_eq!((blur.title.as_deref(), row("cg00_x")), (Some("Blur Radius"), None));
    assert_eq!(blur.tweak.and_then(|c| c.step), Some(0.5));
    // One over two is a row whose parts are its own X and Y, not the vector's Y and Z, each with its own default.
    let pair = ["cg00_y", "cg00_z"].map(|k| (at(k).title.unwrap(), at(k).tweak.unwrap().default.unwrap()));
    assert_eq!(pair, [("Pair X".to_owned(), "1".to_owned()), ("Pair Y".to_owned(), "2".to_owned())]);
    assert_eq!(row("cg00_y"), row("cg00_z"));
    // The component no tweak reads isn't this type's.
    let cg = entry(&rec, "cg00_x");
    assert!(rec.shows(cg, "cg00_x") && !rec.shows(cg, "cg00_w"));
    // Without a library the calls answer as if there were no techsetdefs.
    let (rec, _) = record(RecordingAsset::seeded("m", seed(&[("materialType", "lit")]), None), MATERIAL);
    assert_eq!(entry(&rec, "materialType").combo_options, "");
    assert_eq!(entry(&rec, "colorMap").category, "Material");
}

/// GitHub #3: a tweak's fields come from two deffile entries. Two floats are one row under the tweak's title, and so
/// are the last component of one vector and the first of the next.
#[test]
fn a_tweak_over_several_entries_is_one_row() {
    let seed_1 = tweak("flickerSeed", "Layer1", Some("Flicker Seed"), 1.0, &["flickerSeedU", "flickerSeedV"]);
    let zoom_3 = tweak("zoomUVs3", "Layer3", Some("Zoom"), 2.0, &["cg06_w", "cg07_x"]);
    let lib = FakeLibrary { types: vec![("lit", "Geometry")], tweaks: vec![("lit", seed_1), ("lit", zoom_3)], union: vec![] };
    let host = RecordingAsset::seeded("m", seed(&[]), Some(Arc::new(lib)));
    let (rec, w) = record(
        host,
        "Asset.AddEntry_Float( \"flickerSeedU\", 0 ).SetTitle( \"Flicker SeedU\" ).Show( false ); \
         Asset.AddEntry_Float( \"flickerSeedV\", 0 ).SetTitle( \"Flicker SeedV\" ).Show( false ); \
         Asset.AddEntry_Vector2( \"cg06_z\", \"cg06_w\", 0, 0 ).Show( false ); \
         Asset.AddEntry_Vector2( \"cg07_x\", \"cg07_y\", 0, 0 ).Show( false ); \
         Asset.AddEntry_Float( \"moved\", 0 ).Show( false ); \
         Asset.AddTechsetdefMaterialEntries( \"Material\", \"lit\" ); \
         Asset.BeginCategory( \"Special\" ); Asset.ShowEntry( \"flickerSeedV\" );",
    );
    assert!(w.is_empty(), "{w:?}");
    let title = |key: &str| rec.tweak_layout(key).and_then(|l| l.title);
    let row = |key: &str| rec.tweak_layout(key).and_then(|l| l.tweak).and_then(|c| c.vector_key);
    assert_eq!(title("flickerSeedU").as_deref(), Some("Flicker Seed X"));
    assert_eq!((title("cg06_w").as_deref(), title("cg07_x").as_deref()), (Some("Zoom X"), Some("Zoom Y")));
    assert!(row("cg06_w").is_some() && row("cg06_w") == row("cg07_x"));
    assert!(row("flickerSeedU").is_some() && row("flickerSeedU") != row("cg06_w"));
    for (key, shown) in [("cg06_z", false), ("cg06_w", true), ("cg07_x", true), ("cg07_y", false), ("moved", false)] {
        assert_eq!(rec.shows(entry(&rec, key), key), shown, "{key}");
    }
    // A later ShowEntry has the last word on where its entry goes.
    assert_eq!((title("flickerSeedV"), entry(&rec, "flickerSeedV").category.as_str()), (None, "Special"));
}
