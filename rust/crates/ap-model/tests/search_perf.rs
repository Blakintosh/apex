//! Search speed over a synthetic corpus the size of the real one (~100k assets, 150 properties each, ~15M in all).
//! The bounds are asserted in release builds only (`cargo test --release -p ap-model --test search_perf`); a debug
//! build runs the same queries and checks the answers. Properties are generated on the walk from shared tables, so the
//! corpus itself is small and a scan allocates nothing per property, as a record over a raw GDT body would not.

#![allow(clippy::disallowed_methods, reason = "a benchmark reads the clock")]
#![allow(clippy::print_stderr, reason = "a benchmark reports its timings")]

use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ap_gdf::AssetSchema;
use ap_model::query::{self, AssetView, match_all, parse};

const ASSETS: usize = 100_000;
const PROPS_PER_ASSET: usize = 150;

struct Tables {
    keys: Vec<String>,
    values: Vec<String>,
    types: Vec<String>,
    gdts: Vec<String>,
    schema: Arc<AssetSchema>,
}

struct Synth<'t> {
    t: &'t Tables,
    i: usize,
    name: String,
}

impl AssetView for Synth<'_> {
    fn name(&self) -> &str {
        &self.name
    }
    fn type_name(&self) -> &str {
        &self.t.types[self.i % self.t.types.len()]
    }
    fn gdt_name(&self) -> &str {
        &self.t.gdts[(self.i / 7) % self.t.gdts.len()]
    }
    fn props(&self, visit: &mut dyn FnMut(&str, &str) -> ControlFlow<()>) {
        for (k, key) in self.t.keys.iter().enumerate() {
            let value = &self.t.values[(self.i * 31 + k * 7) % self.t.values.len()];
            if visit(key, value).is_break() {
                return;
            }
        }
    }
    fn changed_this_session(&self) -> bool {
        self.i.is_multiple_of(1000)
    }
    fn has_problems(&self) -> bool {
        self.i.is_multiple_of(500)
    }
    fn schema(&self) -> Option<&AssetSchema> {
        Some(&self.t.schema)
    }
}

fn tables() -> Tables {
    let mut keys: Vec<String> = (0..PROPS_PER_ASSET - 3).map(|k| format!("someProperty{k:03}Name")).collect();
    keys.push("damage".into());
    keys.push("minDamage".into());
    keys.push("fireType".into());
    let mut values: Vec<String> = (0..60).map(|v| format!("{v}.5")).collect();
    values.extend(["auto", "single", "weapon_ak47", "Some Longer Text Value", ""].map(str::to_owned));
    let types =
        ["weapon", "weaponcamo", "xmodel", "xanim", "fx", "material", "image", "sound", "scriptbundle", "tracer"]
            .iter()
            .cycle()
            .take(30)
            .enumerate()
            .map(|(i, t)| if i < 10 { (*t).to_owned() } else { format!("{t}{i}") })
            .collect();
    let gdts = (0..200).map(|g| format!("source_data/pack{}/file_{g:03}.gdt", g % 9)).collect();
    // A schema whose defaults the damage property sits off (damage values are N.5, the default is 100).
    let mut damage = ap_gdf::PropertyDef::new("damage", "Damage", "c", ap_gdf::PropertyKind::Number, "");
    damage.default = "100".into();
    let mut fire = ap_gdf::PropertyDef::new("fireType", "Fire", "c", ap_gdf::PropertyKind::Text, "");
    fire.default = "zzz".into();
    let schema = Arc::new(AssetSchema::new("any", "any.gdf", vec![damage, fire]));
    Tables { keys, values, types, gdts, schema }
}

fn corpus(t: &Tables) -> Vec<Synth<'_>> {
    (0..ASSETS)
        .map(|i| Synth {
            t,
            i,
            name: format!("{}_{}_{i:06}", ["zm", "mp", "cp"][i % 3], ["ak47", "mg42", "pistol", "fx_boom"][i % 4]),
        })
        .collect()
}

fn timed<T>(label: &str, bound: Duration, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = f();
    let took = start.elapsed();
    eprintln!("{label}: {took:?}");
    #[cfg(not(debug_assertions))]
    assert!(took < bound, "{label} took {took:?}, over {bound:?}");
    #[cfg(debug_assertions)]
    let _ = bound;
    out
}

#[test]
fn ap_brw_22_name_type_and_gdt_queries_over_100k_assets_are_fast() {
    let t = tables();
    let assets = corpus(&t);
    let cheap = Duration::from_millis(100); // the target is 30 ms; the bound is for slow, noisy machines

    let name = timed("name 'mg42'", cheap, || match_all(&assets, &parse("mg42")));
    assert_eq!(name.len(), ASSETS / 4);
    let two = timed("name 'zm mg42'", cheap, || match_all(&assets, &parse("zm mg42")));
    assert_eq!(two.len(), (0..ASSETS).filter(|i| i % 12 == 9).count());
    let ty = timed("type:weapon", cheap, || match_all(&assets, &parse("type:weapon")));
    assert!(ty.len() > ASSETS / 30);
    let exact = timed("type:\"xmodel\"", cheap, || match_all(&assets, &parse("type:\"xmodel\"")));
    assert_eq!(exact.len(), (0..ASSETS).filter(|i| i % 30 == 2).count());
    let gdt = timed("gdt:file_01 type:fx", cheap, || match_all(&assets, &parse("gdt:file_01 type:fx")));
    assert!(!gdt.is_empty());
    let changed = timed("is:changed", cheap, || match_all(&assets, &parse("is:changed")));
    assert_eq!(changed.len(), ASSETS / 1000);
    let problems = timed("is:problems", cheap, || match_all(&assets, &parse("is:problems")));
    assert_eq!(problems.len(), ASSETS / 500);
}

#[test]
fn ap_brw_22_ranking_a_broad_query_over_100k_assets_is_fast() {
    let t = tables();
    let assets = corpus(&t);
    let hits = vec![match_all(&assets, &parse("_"))];
    assert_eq!(hits[0].len(), ASSETS);
    let ranked = timed("rank '_' over every hit", Duration::from_millis(250), || query::rank_results(&hits, None, "_"));
    assert_eq!(ranked.rows.len(), query::FLAT_RESULT_LIMIT);
    assert!(!ranked.note.is_empty());
    let (top, total) = timed("menu top 50", Duration::from_millis(250), || query::menu_top(&hits, "_"));
    assert_eq!((top.len(), total), (50, hits[0].len()));
}

#[test]
fn ap_brw_22_property_scans_over_15m_properties_finish_and_agree() {
    let t = tables();
    let assets = corpus(&t);
    let scan = Duration::from_millis(4000);

    // Every asset has a `damage` key, found at the end of its 150 properties.
    let all = timed("prop:damage", scan, || match_all(&assets, &parse("prop:damage")));
    assert_eq!(all.len(), ASSETS);
    // Values come from a shared table: how many assets hold 'auto' at fireType is fixed by the generator.
    let expect =
        (0..ASSETS).filter(|i| t.values[(i * 31 + (PROPS_PER_ASSET - 1) * 7) % t.values.len()] == "auto").count();
    let auto = timed("prop:fireType=auto", scan, || match_all(&assets, &parse("prop:fireType=auto")));
    assert_eq!(auto.len(), expect);
    let num = timed("prop:minDamage>=30", scan, || match_all(&assets, &parse("prop:minDamage>=30")));
    assert!(!num.is_empty() && num.len() < ASSETS);
    // A value that is nowhere forces every property of every asset to be read.
    let none = timed("prop:=nowhere (15M reads)", scan, || match_all(&assets, &parse("prop:=nowhere")));
    assert!(none.is_empty());
    let miss = timed("prop:nothingNamedThis", scan, || match_all(&assets, &parse("prop:nothingNamedThis")));
    assert!(miss.is_empty());
    let off = timed("is:modified", scan, || match_all(&assets, &parse("is:modified")));
    assert_eq!(off.len(), ASSETS, "damage is N.5 against a default of 100 in nearly every row");
    let both =
        timed("type:weapon prop:damage>=30", scan, || match_all(&assets, &parse("type:\"weapon\" prop:damage>=30")));
    assert!(!both.is_empty());
}
