use std::rc::Rc;
use std::sync::Arc;

use super::*;
use crate::mapper;
use crate::parse::parse_source;

const SRC: &str = "void GenerateUI( asset Asset )
{
	Asset.BeginCategory( \"A\" );
	Asset.AddEntry_CheckBox( \"full\", true );
	Asset.AddEntry_String( \"late\", \"\" ).Show( false );
	if ( Asset.GetEntryBool( \"full\" ) )
	{
		Asset.AddEntry_String( \"b\", \"\" );
		Asset.AddEntry_String( \"c\", \"\" );
		Asset.AddEntry_String( \"d\", \"\" );
	}
	if ( Asset.GetEntryValue( \"where\" ) == \"moved\" ) { Asset.BeginCategory( \"Z\" ); Asset.ShowEntry( \"b\" ); }
	else if ( Asset.GetEntryValue( \"where\" ) != \"keep\" ) { Asset.BeginCategory( \"B\" ); Asset.ShowEntry( \"late\" ); }
	Asset.AddEntry_String( \"where\", \"\" );
	if ( Asset.GetEntryValue( \"where\" ) == \"fail\" ) Asset.Missing( \"x\".Left( -1 ) );
	Asset.AddEntry_Combo( \"pick\", \"One{1} | Two{2}\" );
}
";

/// Loads `src` as type `t` the way the loader does, returning the runtime and the schema.
fn setup(src: &str) -> (GdfRuntime, Arc<AssetSchema>) {
    let mut prog = Program::default();
    parse_source(src, &mut prog).unwrap();
    let host = Rc::new(RecordingAsset::new(None));
    let mut warnings = Vec::new();
    interp::run(&prog, "GenerateUI", host.clone(), &mut |w| warnings.push(w.to_owned()));
    assert!(warnings.is_empty(), "{warnings:?}");
    let rec = host.take_recording();
    let schema = Arc::new(mapper::build("t", &rec));
    let placed: Vec<String> = rec.entries().filter(|e| e.placed).flat_map(|e| e.names.clone()).collect();
    let rt = GdfRuntime::new(None);
    rt.register("t", Arc::new(prog), &placed);
    (rt, schema)
}

fn seed(pairs: &[(&str, &str)]) -> Arc<CiMap<String>> {
    Arc::new(pairs.iter().map(|(k, v)| (*k, (*v).to_owned())).collect())
}

fn keys(s: &AssetSchema) -> Vec<String> {
    s.properties.iter().map(|p| format!("{}:{}", p.key, p.category)).collect()
}

#[test]
fn overlay_rules_and_read_set() {
    let (rt, schema) = setup(SRC);
    assert!(rt.has("T") && !rt.has("other"));
    let o = rt.evaluate_overlay("t", "a", &seed(&[("full", "0")]), &schema, false).unwrap();
    assert!(!o.rules.get("b").unwrap().visible, "not added for this asset: hidden");
    assert!(o.rules.get("full").unwrap().visible);
    assert_eq!(o.rules.get("pick").unwrap().choices.as_deref(), Some(&["1".to_owned(), "2".to_owned()][..]));
    assert_eq!(o.rules.get("pick").unwrap().choice_labels.as_deref(), Some(&["One".to_owned(), "Two".to_owned()][..]));
    assert!(o.affected_by("full") && o.affected_by("where") && !o.affected_by("pick"));
    let layout = o.layout.as_ref().unwrap();
    assert_eq!(layout.get("late").map(|l| (l.category.as_str(), l.placed)), Some(("B", true)));
}

#[test]
fn overlays_are_cached_by_what_the_run_read() {
    let (rt, schema) = setup(SRC);
    let first = rt.evaluate_overlay("t", "a", &seed(&[("full", "1"), ("pick", "1")]), &schema, false).unwrap();
    // `pick` was never read, and the script never asked the name: the same overlay answers.
    let again = rt.evaluate_overlay("t", "other", &seed(&[("full", "1"), ("pick", "2")]), &schema, false).unwrap();
    assert!(Arc::ptr_eq(&first, &again));
    assert_eq!(cached_count(&rt, "t"), 1);
    // A read key that differs is a new run.
    let moved = rt.evaluate_overlay("t", "a", &seed(&[("where", "moved")]), &schema, false).unwrap();
    assert!(!Arc::ptr_eq(&first, &moved));
    assert_eq!(cached_count(&rt, "t"), 2);
    // A failed run is "show everything", and is cached too.
    assert!(rt.evaluate_overlay("t", "a", &seed(&[("where", "fail")]), &schema, false).is_none());
    assert_eq!(cached_count(&rt, "t"), 3);
    for i in 0..10 {
        rt.evaluate_overlay("t", "a", &seed(&[("where", &format!("w{i}"))]), &schema, false);
    }
    assert_eq!(cached_count(&rt, "t"), CACHED_PER_TYPE);
    // Diagnostics runs skip the cache.
    rt.evaluate_overlay("t", "a", &seed(&[("where", "legacy")]), &schema, true);
    assert_eq!(cached_count(&rt, "t"), CACHED_PER_TYPE);
    // Registering again drops the type's overlays; reset forgets everything.
    rt.register("t", Arc::new(Program::default()), &[]);
    assert_eq!(cached_count(&rt, "t"), 0);
    rt.reset();
    assert!(!rt.has("t"));
}

#[test]
fn arrange_follows_the_run() {
    let (rt, schema) = setup(SRC);
    assert_eq!(keys(&schema), ["full:A", "b:A", "c:A", "d:A", "late:B", "where:B", "pick:B"]);
    // The default state: nothing moves, so the schema itself comes back.
    let o = rt.evaluate_overlay("t", "a", &seed(&[]), &schema, false).unwrap();
    assert!(Arc::ptr_eq(&rt.arrange(&schema, Some(&o)), &schema));
    assert!(Arc::ptr_eq(&rt.arrange(&schema, None), &schema));
    // ShowEntry moves b to Z (and what follows is registered there); late, which the schema run placed, keeps the
    // schema's section and goes last.
    let o = rt.evaluate_overlay("t", "a", &seed(&[("where", "moved")]), &schema, false).unwrap();
    let arranged = rt.arrange(&schema, Some(&o));
    assert_eq!(keys(&arranged), ["full:A", "c:A", "d:A", "b:Z", "where:Z", "pick:Z", "late:B"]);
    // Computed once per overlay.
    assert!(Arc::ptr_eq(&arranged, &rt.arrange(&schema, Some(&o))));
}

#[test]
fn a_run_that_drops_most_entries_fails_open() {
    let (rt, schema) = setup(
        "void GenerateUI( asset Asset ) { Asset.AddEntry_CheckBox( \"on\", true ); \
         if ( Asset.GetEntryBool( \"on\" ) ) { for ( int i = 0; i < 6; i++ ) Asset.AddEntry_String( \"k\" + i, \"\" ); } }",
    );
    assert_eq!(schema.properties.len(), 7);
    assert!(rt.evaluate_overlay("t", "a", &seed(&[("on", "0")]), &schema, false).is_none());
    assert!(rt.evaluate_overlay("t", "a", &seed(&[("on", "1")]), &schema, false).is_some());
}

#[test]
fn enablers_are_found_by_trying() {
    let (rt, _) = setup(
        "void GenerateUI( asset Asset ) { Asset.AddEntry_Combo( \"mode\", \"a|b|c\" ); Asset.AddEntry_CheckBox( \"on\", false ); \
         Asset.AddEntry_Float( \"x\", 1 ).Enable( Asset.GetEntryValue( \"mode\" ) == \"c\" ); \
         Asset.AddEntry_Float( \"y\", 1 ).Enable( Asset.GetEntryBool( \"on\" ) ); \
         Asset.AddEntry_Float( \"z\", 1 ).Enable( false ); }",
    );
    let candidates =
        [("on".to_owned(), vec!["1".to_owned()]), ("mode".to_owned(), vec!["b".to_owned(), "c".to_owned()])];
    let disabled = ["x".to_owned(), "y".to_owned(), "z".to_owned()];
    let found = rt.find_enablers("t", "a", &CiMap::new(), &disabled, &candidates, &|| false);
    assert_eq!(found.get("x"), Some(&("mode".to_owned(), "c".to_owned())));
    assert_eq!(found.get("y"), Some(&("on".to_owned(), "1".to_owned())));
    assert!(found.get("z").is_none());
    assert!(rt.find_enablers("t", "a", &CiMap::new(), &disabled, &candidates, &|| true).is_empty());
    assert!(rt.find_enablers("nope", "a", &CiMap::new(), &disabled, &candidates, &|| false).is_empty());
}

#[test]
fn runtime_and_overlays_cross_threads() {
    fn shared<T: Send + Sync>() {}
    shared::<GdfRuntime>();
    shared::<Arc<SchemaOverlay>>();
    shared::<Arc<Program>>();
    shared::<crate::loader::Loaded>();
}
