//! Every techsetdef of a real install (read only): each loads for every prefix it allows, its elements evaluate over
//! `material.awi`'s defaults, and every technique binds to the shader cache. Skipped unless `APEX_TEST_BO3` names the
//! install root. With `APEX_RENDER_DATA_ORACLE` naming the C# oracle's dumps (`oracle-techsets`), it is compared with
//! what the C# produced line for line: the techsets, real GDT materials evaluated and bound, and the material
//! editor's answers (the ones `ap-gdf`'s material overlays are built from). The dumps hold Activision's data, so
//! they are not committed.

#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used, reason = "a test fails by panicking")]
#![allow(clippy::disallowed_methods, reason = "integration test reads a BO3 install, read only")]
#![allow(clippy::print_stderr, reason = "the corpus numbers are the point of this test")]

mod techsets_support;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use ap_render_data::shaders::{ShaderCache, ShaderCachePaths, ShaderCachePolicy};
use ap_render_data::techsets::{MaterialType, TechsetdefLibrary, evaluate_material};
use techsets_support::{diff, dump_bindings, dump_evaluation, dump_library, dump_techset, e, unesc};

struct Corpus {
    lib: TechsetdefLibrary,
    shaders: ShaderCache,
    defaults: HashMap<String, String>,
}

fn corpus(root: &str) -> Corpus {
    let root = Path::new(root);
    let lib = TechsetdefLibrary::new(&root.join("share").join("raw").join("techsetdefs_stable_toolsgfx")).unwrap();
    // APE's cache only: nothing is compiled or written.
    let policy = ShaderCachePolicy { use_ape_cache: true, use_apex_cache: false, compile_missing: false };
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ap-render-data-corpus-cache");
    let shaders = ShaderCache::new(ShaderCachePaths::for_install(root, &scratch), policy, None);
    let awi = std::fs::read(root.join("deffiles").join("material.awi")).unwrap();
    let defaults = ap_gdf::defaults::parse(&ap_gdf::text::decode_text(&awi));
    Corpus { lib, shaders, defaults }
}

fn techsets_dump(c: &Corpus) -> (String, usize) {
    let mut out = String::new();
    let mut count = 0;
    for file in c.lib.files() {
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        if c.lib.find_file(&name) != Some(file) {
            continue;
        }
        let t0 = match c.lib.load(&name, MaterialType::None) {
            Ok(t) => t,
            Err(err) => panic!("{name} fails to load: {err}"),
        };
        let mut types = vec![MaterialType::None];
        for p in &t0.globals.available_prefixes {
            if !types.contains(p) {
                types.push(*p);
            }
        }
        for mt in types {
            let t = c.lib.load(&name, mt).unwrap();
            count += 1;
            dump_techset(&mut out, &c.lib, &t);
            dump_evaluation(&mut out, &evaluate_material(&t, &c.defaults, None));
            dump_bindings(&mut out, &c.shaders, &t, &c.defaults, false);
            for w in t.warnings() {
                let _ = writeln!(out, "W\t{}", e(&w));
            }
        }
    }
    (out, count)
}

#[test]
fn every_techsetdef_loads_evaluates_and_binds_like_the_csharp() {
    let Ok(root) = std::env::var("APEX_TEST_BO3") else { return };
    let c = corpus(&root);
    let clock = std::time::Instant::now();
    let (got, count) = techsets_dump(&c);
    let binds = got.lines().filter(|l| l.starts_with("B\t")).count();
    let misses = got.lines().filter(|l| l.starts_with("B!\t")).count();
    eprintln!(
        "techsets: {} files, {count} techsets (per prefix) in {} ms; {binds} stages bound, {misses} not cached",
        c.lib.files().len(),
        clock.elapsed().as_millis()
    );
    let unexpected: Vec<&str> =
        got.lines().filter(|l| l.starts_with("B!\t") && !l.contains("\tShaderCacheMissException\t")).collect();
    assert!(unexpected.is_empty(), "stages failed other than by a cache miss:\n{}", unexpected.join("\n"));

    let Ok(oracle) = std::env::var("APEX_RENDER_DATA_ORACLE") else { return };
    let want = std::fs::read_to_string(format!("{oracle}.techsets")).unwrap();
    let (want, fixed) = accept_osg5_bindings(&want, &got);
    let d = diff(&want, &got, 40);
    assert!(d.is_empty(), "techsets differ from the C#:\n{}", d.join("\n"));
    eprintln!("techsets: identical to the C# ({} lines; {fixed} geometry stages the C# failed to bind)", got.lines().count());
}

#[test]
fn gdt_materials_evaluate_and_bind_like_the_csharp() {
    let (Ok(root), Ok(oracle)) = (std::env::var("APEX_TEST_BO3"), std::env::var("APEX_RENDER_DATA_ORACLE")) else {
        return;
    };
    let c = corpus(&root);
    let want = std::fs::read_to_string(format!("{oracle}.materials")).unwrap();
    let mut got = String::new();
    let mut count = 0;
    let mut lines = want.lines().peekable();
    while let Some(header) = lines.next() {
        let Some(rest) = header.strip_prefix("#M\t") else { continue };
        got.push_str(header);
        got.push('\n');
        let h: Vec<&str> = rest.split('\t').collect();
        let (ty, prefix) = (unesc(h[2]).unwrap_or_default(), h[3]);
        let mut fields = HashMap::new();
        while let Some(l) = lines.next_if(|l| !l.starts_with("#M\t")) {
            if let Some(kv) = l.strip_prefix("f\t") {
                let (k, v) = kv.split_once('\t').unwrap();
                got.push_str(l);
                got.push('\n');
                fields.insert(unesc(k).unwrap_or_default(), unesc(v).unwrap_or_default());
            }
        }
        let mt = MaterialType::from_prefix(prefix).unwrap();
        let t = c.lib.load(&ty, mt).unwrap();
        count += 1;
        dump_evaluation(&mut got, &evaluate_material(&t, &fields, None));
        dump_bindings(&mut got, &c.shaders, &t, &fields, true);
    }
    let (want, fixed) = accept_osg5_bindings(&want, &got);
    let d = diff(&want, &got, 40);
    assert!(d.is_empty(), "GDT materials differ from the C#:\n{}", d.join("\n"));
    eprintln!("materials: {count} GDT materials evaluated and bound identically to the C# ({fixed} geometry stages the C# failed to bind)");
}

/// The C# dump with each stage that threw reading an OSG5 signature (a stream-out geometry shader; the C# misread its
/// layout, ap_rnd_fix_osg5_signatures) taken from the Rust dump, when the Rust bound that same stage; and how many.
fn accept_osg5_bindings(want: &str, got: &str) -> (String, usize) {
    const THROW: &str = "\tArgumentOutOfRangeException\tSpecified argument was out of the range of valid values.";
    let got: Vec<&str> = got.lines().collect();
    let mut fixed = 0;
    let mut out = String::new();
    for (i, w) in want.lines().enumerate() {
        let line = match (w.strip_prefix("B!\t").and_then(|r| r.strip_suffix(THROW)), got.get(i)) {
            (Some(stage), Some(g)) if g.strip_prefix("B\t").is_some_and(|r| r.starts_with(&format!("{stage}\t"))) => {
                fixed += 1;
                *g
            }
            _ => w,
        };
        out.push_str(line);
        out.push('\n');
    }
    (out, fixed)
}

/// The material editor's answers (categories, types, tweaks, the every-type layout): what `ap-gdf`'s material
/// overlays are computed from, so equal answers give the C#'s overlays (ap-gdf's corpus test checks those against
/// the same answers recorded from the C#).
#[test]
fn the_material_editor_answers_like_the_csharp() {
    let Ok(root) = std::env::var("APEX_TEST_BO3") else { return };
    let c = corpus(&root);
    let clock = std::time::Instant::now();
    let categories = c.lib.material_categories().unwrap();
    let index_ms = clock.elapsed().as_millis();
    let clock = std::time::Instant::now();
    let union = c.lib.tweak_union().unwrap();
    eprintln!("library: type index {index_ms} ms, every-type layout {} ms ({} fields)", clock.elapsed().as_millis(), union.len());
    // Apex.Shots LiveMaterialRules: the Material Category list holds the techsetdef categories.
    for want in ["Geometry", "Geometry Advanced", "Decal", "Effect", "2d"] {
        assert!(categories.iter().any(|c| c == want), "{want} is a category: {categories:?}");
    }
    // The Material section's first field is titled as most techsetdefs title it.
    assert!(union.iter().any(|(f, t)| f == "colorMap" && t.title.as_deref() == Some("Color Map")), "colorMap's union title");

    // material.awi through ap-gdf's trait, as the deffile host calls see it.
    let gdf: Arc<dyn ap_gdf::techset::TechsetdefLibrary> = Arc::new(TechsetdefLibrary::new(c.lib.root()).unwrap());
    assert_eq!(ap_gdf::techset::new_material_type(Some(gdf.as_ref())).as_deref(), Some("lit"));
    assert!(gdf.is_material_type(" LIT ").unwrap());

    let Ok(oracle) = std::env::var("APEX_RENDER_DATA_ORACLE") else { return };
    let want = std::fs::read_to_string(format!("{oracle}.library")).unwrap();
    let got = dump_library(&c.lib);
    let d = diff(&want, &got, 40);
    assert!(d.is_empty(), "the library answers differently from the C#:\n{}", d.join("\n"));
    eprintln!("library: {} answers identical to the C#", got.lines().count());
}
