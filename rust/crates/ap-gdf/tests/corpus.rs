//! Loads every deffile of a real BO3 install through the interpreter (read only) and checks each type's entry and
//! property counts against what the C# loader produced for the same install. Skipped unless `APEX_TEST_BO3` names
//! the install root; it only ever reads `<root>/deffiles`.
//!
//! With `APEX_GDF_ORACLE` naming the dumps the C# oracle wrote over the same deffiles (no techsetdefs), it also
//! compares every property of every schema, two overlays per type with their arranged forms, every deffile button
//! clicked on a bare asset, and the scraped defaults of every `.awi`, field by field. With
//! `APEX_GDF_TECHSETS_ORACLE`, material.awi runs against the C# techsetdef library's recorded answers and its schema
//! and per-type overlays are compared too. The oracle is a small console program over Apex's own build (see the
//! port notes); its dumps contain Activision's deffile text, so they are not committed.

#![allow(clippy::disallowed_methods, reason = "integration test reads a BO3 install, read only")]
#![allow(clippy::print_stderr, reason = "the corpus numbers are the point of this test")]
#![allow(clippy::panic, reason = "a test fails by panicking")]
#![allow(clippy::expect_used, clippy::unwrap_used, reason = "test helpers: a failed expect is a failed test")]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use ap_gdf::techset::{TechsetdefLibrary, TechsetdefTweak, TweakRange};
use ap_gdf::{CiMap, GdfRuntime, load_all};
use common::{DirSource, diff, dump, dump_buttons, dump_defaults, dump_overlay, dump_overlays};

/// (type, entries GenerateUI registered, schema properties) from the C# `GdfSchemaLoader` over the user's install,
/// without techsetdefs (material's techset-driven layout needs the install's ToolsGfx library, which is not ported).
const CSHARP_COUNTS: &[(&str, usize, usize)] = &[
    ("accolade", 8, 8),
    ("accoladelist", 42, 41),
    ("aiassassination", 29, 27),
    ("aifxtable", 17, 11),
    ("aimtable", 125, 125),
    ("ainames", 177, 165),
    ("aitype", 162, 137),
    ("attachment", 116, 116),
    ("attachmentcosmeticvariant", 66, 114),
    ("attachmentunique", 370, 450),
    ("attackables", 10, 10),
    ("beam", 92, 160),
    ("bonuszmdata", 1152, 1085),
    ("botsettings", 88, 88),
    ("bulletweapon", 1228, 1287),
    ("bullet_penetration", 109, 109),
    ("cgmediatable", 147, 147),
    ("character", 90, 86),
    ("charactercustomizationtable", 44, 42),
    ("characterweaponcustomsettings", 13, 13),
    ("codfuanims", 83, 83),
    ("collectible", 14, 14),
    ("collectiblelist", 35, 34),
    ("containers", 8, 10),
    ("customizationcolor", 1700, 1956),
    ("cybercomweapon", 191, 191),
    ("destructiblecharacterdef", 206, 185),
    ("destructibledef", 712, 902),
    ("destructiblepiece", 156, 156),
    ("doors", 29, 27),
    ("dualwieldprojectileweapon", 577, 581),
    ("dualwieldweapon", 497, 509),
    ("duprenderbundle", 780, 780),
    ("emblem", 4, 4),
    ("entityfximpacts", 60, 60),
    ("entityfxtable", 10, 10),
    ("entitysoundimpacts", 32, 32),
    ("flametable", 122, 122),
    ("fog", 33, 33),
    ("footsteptable", 7, 7),
    ("fxcharacterdef", 112, 85),
    ("gallery_image", 5, 5),
    ("gallery_imagelist", 13, 12),
    ("gamedifficulty", 61, 58),
    ("gasweapon", 833, 839),
    ("gibcharacterdef", 51, 41),
    ("glass", 14, 14),
    ("grenadeweapon", 902, 908),
    ("image", 44, 42),
    ("impactsfxtable", 2, 2),
    ("impactsoundstable", 3, 3),
    ("killcam", 11, 11),
    ("killstreak", 104, 106),
    ("laser", 16, 25),
    ("lensflare", 97, 96),
    ("light", 1, 1),
    ("lightdescription", 36, 45),
    ("locdmgtable", 22, 22),
    ("maptable", 38, 34),
    ("maptableentry", 50, 50),
    ("maptableloadingimages", 38, 34),
    ("material", 767, 909),
    ("medal", 5, 5),
    ("medalcase", 22, 21),
    ("medalcaseentry", 10, 10),
    ("medaltable", 52, 51),
    ("meleeweapon", 160, 160),
    ("mpbody", 22, 22),
    ("mpdialog", 62, 62),
    ("mpdialog_commander", 238, 238),
    ("mpdialog_player", 251, 251),
    ("mpdialog_scorestreak", 35, 35),
    ("mpdialog_taacom", 67, 67),
    ("objective", 35, 37),
    ("objectivelist", 23, 22),
    ("physconstraints", 82, 97),
    ("physpreset", 22, 22),
    ("playerbodystyle", 28, 26),
    ("playerbodytype", 397, 395),
    ("playerfxtable", 18, 18),
    ("playerhead", 4, 4),
    ("playerhelmetstyle", 15, 15),
    ("playersoundstable", 205, 205),
    ("player_character", 17, 17),
    ("postfxbundle", 750, 750),
    ("projectileweapon", 1234, 1284),
    ("ragdollsettings", 11, 11),
    ("rumble", 13, 13),
    ("sanim", 671, 16),
    ("scriptbundle", 2864, 9),
    ("sentientevents", 135, 135),
    ("sharedweaponsounds", 43, 43),
    ("shellshock", 36, 36),
    ("sitrep", 4, 3),
    ("ssi", 26, 28),
    ("surfacefxtable", 40, 40),
    ("surfacesounddef", 40, 40),
    ("tagfx", 41, 1),
    ("teamcolorfx", 17, 17),
    ("tracer", 19, 34),
    ("trainingsimrating", 8, 8),
    ("trainingsimratinglist", 7, 6),
    ("turretanims", 25, 25),
    ("turretweapon", 533, 541),
    ("vehicle", 436, 496),
    ("vehiclecustomsettings", 389, 54),
    ("vehiclefxdef", 102, 102),
    ("vehicleriders", 554, 7),
    ("vehiclesounddef", 523, 523),
    ("weaponcamo", 4878, 5253),
    ("weaponcamotable", 12, 12),
    ("xanim", 842, 647),
    ("xcam", 271, 274),
    ("xmodel", 143, 213),
    ("xmodelalias", 50, 50),
    ("zbarrier", 122, 146),
];

#[test]
fn every_install_deffile_loads_like_the_csharp() {
    let Ok(root) = std::env::var("APEX_TEST_BO3") else { return };
    let source = DirSource { root: Path::new(&root).join("deffiles") };
    let started = Instant::now();
    let mut warnings = Vec::new();
    let loaded = load_all(&source, None, &mut |w| warnings.push(w.to_owned()));
    let elapsed = started.elapsed();

    let mut names: Vec<&str> = loaded.types.keys().collect();
    names.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(a, b));
    let (mut entries, mut keys) = (0, 0);
    for name in &names {
        let (Some(t), Some(s)) = (loaded.types.get(name), loaded.schemas.get(name)) else { continue };
        eprintln!("{name:<32} entries {:>5}  keys {:>5}", t.entries, s.properties.len());
        entries += t.entries;
        keys += s.properties.len();
    }
    eprintln!("{} deffiles, {entries} entries, {keys} keys in {elapsed:?}; {} warnings", names.len(), warnings.len());
    for w in &warnings {
        eprintln!("warning: {w}");
    }
    assert!(warnings.is_empty(), "every deffile loads without a warning: {warnings:?}");

    let mut mismatches = Vec::new();
    for &(name, want_entries, want_keys) in CSHARP_COUNTS {
        let got = loaded.types.get(name).map(|t| t.entries).zip(loaded.schemas.get(name).map(|s| s.properties.len()));
        if got != Some((want_entries, want_keys)) {
            mismatches.push(format!("{name}: C# {want_entries}/{want_keys}, Rust {got:?}"));
        }
    }
    assert_eq!(names.len(), CSHARP_COUNTS.len(), "the C# loaded {} types", CSHARP_COUNTS.len());
    assert!(mismatches.is_empty(), "entry/key counts differ from the C#: {mismatches:#?}");

    // Apex.Shots LiveSmoke / LiveDisplayRules, the schema side.
    let find = |t: &str, k: &str| loaded.schemas.get(t).and_then(|s| s.find(k).cloned());
    assert!(find("xmodel", "filename").is_some());
    assert_eq!(
        find("bulletweapon", "mods").map(|p| p.category),
        Some("Weapon Perks".to_owned()),
        "ShowEntry recategorises"
    );
    assert_eq!(find("bulletweapon", "twoHanded").map(|p| p.default_visible), Some(false));
    assert_eq!(find("bulletweapon", "adsTransBlendTime").map(|p| p.default_visible), Some(false));
    // MaterialChecks: material.awi's two-digit keys (`string Digit = i;` then a leading 0).
    assert!(find("material", "cg00_x").is_some() && find("material", "colorMap05").is_some());
    assert!(find("material", "cg0_x").is_none());

    if let Ok(oracle) = std::env::var("APEX_GDF_ORACLE") {
        compare_with_oracle(&oracle, &source, &loaded, &warnings);
    }
}

/// The schemas, two overlays per type with their arranged forms, every button of every default-state form, and the
/// scraped defaults of every `.awi`, each against the C# oracle's dump.
fn compare_with_oracle(oracle: &str, source: &DirSource, loaded: &ap_gdf::Loaded, warnings: &[String]) {
    let read = |suffix: &str| std::fs::read_to_string(format!("{oracle}{suffix}")).expect("the oracle dump reads");

    let d = diff(&read(""), &dump(loaded, warnings));
    assert!(d.is_empty(), "schemas differ from the C# oracle:\n{}", d.join("\n"));

    let runtime = GdfRuntime::new(None);
    loaded.register_all(&runtime);
    let (got, overlays) = dump_overlays(&runtime, loaded);
    let d = diff(&read(".overlays"), &got);
    assert!(d.is_empty(), "overlays differ from the C# oracle:\n{}", d.join("\n"));

    // No real button runs long; a runaway one would stop here where the C#'s five-second clock stops it.
    let (got, clicks) = dump_buttons(&runtime, loaded, 5_000_000);
    let d = diff(&read(".buttons"), &got);
    assert!(d.is_empty(), "button runs differ from the C# oracle:\n{}", d.join("\n"));

    let (got, files) = dump_defaults(source);
    let d = diff(&read(".defaults"), &got);
    assert!(d.is_empty(), "scraped defaults differ from the C# oracle:\n{}", d.join("\n"));
    eprintln!(
        "oracle: schemas, {overlays} overlays, {clicks} button runs and the defaults of {files} files identical to the C#"
    );
}

/// The techsetdef answers the C# library gave, read back from the oracle's dump.
struct DumpLibrary {
    categories: Vec<String>,
    types: CiMap<Vec<String>>,
    category_of: CiMap<String>,
    tweaks: CiMap<Vec<TechsetdefTweak>>,
    union: Vec<(String, TechsetdefTweak)>,
}

fn unesc(s: &str) -> Option<String> {
    if s == "\u{2400}" {
        return None;
    }
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    Some(out)
}

fn tweak(f: &[&str]) -> TechsetdefTweak {
    let range = unesc(f[6]).map(|r| {
        let v: Vec<f64> = r.split('\u{1f}').map(|x| x.parse().unwrap_or(0.0)).collect();
        TweakRange { min: v[0], max: v[1], step: v[2] }
    });
    TechsetdefTweak {
        element: unesc(f[0]).unwrap_or_default(),
        category: unesc(f[1]).unwrap_or_default(),
        title: unesc(f[2]),
        sort_index: f[3].parse().unwrap_or(0.0),
        fields: unesc(f[4]).unwrap_or_default().split('\u{1f}').filter(|x| !x.is_empty()).map(str::to_owned).collect(),
        default: unesc(f[5]),
        range,
    }
}

fn push_to<T>(map: &mut CiMap<Vec<T>>, key: &str, item: T) {
    if !map.contains(key) {
        map.insert(key, Vec::new());
    }
    if let Some(v) = map.get_mut(key) {
        v.push(item);
    }
}

impl DumpLibrary {
    fn read(path: &str) -> DumpLibrary {
        let text = std::fs::read_to_string(path).expect("the library dump reads");
        let mut lib = DumpLibrary {
            categories: Vec::new(),
            types: CiMap::new(),
            category_of: CiMap::new(),
            tweaks: CiMap::new(),
            union: Vec::new(),
        };
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f[0] {
                "C" => lib.categories.push(unesc(f[1]).unwrap_or_default()),
                "T" => {
                    let (c, t) = (unesc(f[1]).unwrap_or_default(), unesc(f[2]).unwrap_or_default());
                    push_to(&mut lib.types, &c, t.clone());
                    lib.category_of.insert(&t, c);
                }
                "W" => push_to(&mut lib.tweaks, &unesc(f[1]).unwrap_or_default(), tweak(&f[2..])),
                "U" => lib.union.push((unesc(f[1]).unwrap_or_default(), tweak(&f[2..]))),
                _ => {}
            }
        }
        lib
    }
}

impl TechsetdefLibrary for DumpLibrary {
    fn material_categories(&self) -> Result<Vec<String>, String> {
        Ok(self.categories.clone())
    }
    fn material_types_in(&self, category: &str) -> Result<Vec<String>, String> {
        Ok(self.types.get(category.trim()).cloned().unwrap_or_default())
    }
    fn is_material_type(&self, name: &str) -> Result<bool, String> {
        Ok(self.category_of.contains(name.trim()))
    }
    fn tweaks_of(&self, name: &str) -> Result<Vec<TechsetdefTweak>, String> {
        Ok(self.tweaks.get(name.trim()).cloned().unwrap_or_default())
    }
    fn tweak_union(&self) -> Result<Vec<(String, TechsetdefTweak)>, String> {
        Ok(self.union.clone())
    }
}

/// material.awi's techsetdef host calls against the install's techsetdefs (as the C# library answered them, read
/// from `$APEX_GDF_TECHSETS_ORACLE.library`): the material schema, and an overlay for every material type, against
/// the C#'s. Skipped unless both `APEX_TEST_BO3` and `APEX_GDF_TECHSETS_ORACLE` are set.
#[test]
fn material_follows_the_techsetdefs_like_the_csharp() {
    let (Ok(root), Ok(oracle)) = (std::env::var("APEX_TEST_BO3"), std::env::var("APEX_GDF_TECHSETS_ORACLE")) else {
        return;
    };
    let library: Arc<dyn TechsetdefLibrary> = Arc::new(DumpLibrary::read(&format!("{oracle}.library")));
    let source = DirSource { root: Path::new(&root).join("deffiles") };
    let mut warnings = Vec::new();
    let loaded = load_all(&source, Some(library.clone()), &mut |w| warnings.push(w.to_owned()));
    assert!(warnings.is_empty(), "{warnings:?}");
    let (Some(schema), Some(t)) = (loaded.schemas.get("material"), loaded.types.get("material")) else {
        panic!("material loads");
    };
    let mut got = String::new();
    common::dump_schema(schema, t.entries, &mut got);
    let want = std::fs::read_to_string(format!("{oracle}.material")).expect("the material dump reads");
    let d = diff(&want, &got);
    assert!(d.is_empty(), "the material schema differs from the C#:\n{}", d.join("\n"));

    let runtime = GdfRuntime::new(Some(library.clone()));
    loaded.register_all(&runtime);
    let mut got = String::new();
    let mut count = 0;
    for c in library.material_categories().unwrap_or_default() {
        for ty in library.material_types_in(&c).unwrap_or_default() {
            let mut seed = CiMap::new();
            seed.insert("materialCategory", c.clone());
            seed.insert("materialType", ty.clone());
            let asset = format!("apex_oracle_{ty}");
            let overlay = runtime.evaluate_overlay("material", &asset, &Arc::new(seed), schema, false);
            let arranged = overlay.as_ref().map(|o| runtime.arrange(schema, Some(o)));
            dump_overlay(&mut got, "material", &format!("{c}/{ty}"), overlay.as_deref(), arranged.as_deref());
            count += 1;
        }
    }
    let want = std::fs::read_to_string(format!("{oracle}.materialoverlays")).expect("the overlay dump reads");
    let d = diff(&want, &got);
    assert!(d.is_empty(), "material overlays differ from the C#:\n{}", d.join("\n"));
    eprintln!("techsets: the material schema and {count} material-type overlays identical to the C#");
}

/// The install's types built on one thread and on sixteen are the same thing, warnings and their order included.
#[test]
fn every_install_deffile_loads_the_same_on_one_thread_and_on_many() {
    let Ok(root) = std::env::var("APEX_TEST_BO3") else { return };
    let source = DirSource { root: std::path::Path::new(&root).join("deffiles") };
    let run = |threads: usize| {
        let mut warnings = Vec::new();
        let loaded = ap_gdf::loader::load_all_on(threads, &source, None, &mut |w| warnings.push(w.to_owned()));
        (common::stable_dump(&loaded), warnings)
    };
    let (one, one_warned) = run(1);
    assert!(one == run(1).0, "the dump itself is stable");
    for _ in 0..3 {
        let (many, many_warned) = run(16);
        assert!(one == many, "the schemas and programs differ");
        assert_eq!(one_warned, many_warned);
    }
    assert!(one.len() > 100_000, "the install's types loaded");
}
