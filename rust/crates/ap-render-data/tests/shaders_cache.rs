//! The shader cache over synthetic installs (AP-RND-27/28/29, AP-DATA-85/86): APE's two-level lookup, Apex's cache,
//! and compiling a custom source on a miss through the `ShaderCompiler` trait (a stand-in compiler here). Ports
//! Apex.Shots' `shader-compile` checks.

#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used, reason = "a test fails by panicking")]


mod techsets_support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use ap_render_data::shaders::{
    CacheHash, COMPILE_FLAGS, ShaderCache, ShaderCachePaths, ShaderCachePolicy, ShaderCompiler, ShaderDefine,
    ShaderDependency, ShaderDepsFile, ShaderError, ShaderOrigin, ShaderStage, ShaderVariantKey, seeded,
};
use techsets_support::compiler::{FakeCompiler, touch};
use techsets_support::dxbc::{Cb, Container, var};
use techsets_support::{copy_tree, fixtures, scratch};

struct Install {
    root: PathBuf,
    apex: PathBuf,
}

impl Install {
    fn new(name: &str) -> Install {
        let root = scratch(name);
        let src = root.join("share").join("raw").join("shaders_stable_toolsgfx");
        copy_tree(&fixtures().join("shaders").join("shaders_stable_toolsgfx"), &src);
        let apex = root.join("apex-cache");
        Install { root, apex }
    }

    fn paths(&self) -> ShaderCachePaths {
        ShaderCachePaths::for_install(&self.root, &self.apex)
    }

    fn source(&self, rel: &str) -> PathBuf {
        self.paths().sources.join(rel)
    }

    fn cache(&self, policy: ShaderCachePolicy, compiler: Option<Arc<dyn ShaderCompiler>>) -> ShaderCache {
        ShaderCache::new(self.paths(), policy, compiler)
    }
}

fn container(payload: &[u8]) -> Vec<u8> {
    let mut out = (payload.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(&lz4_flex::block::compress(payload));
    out
}

fn dxbc(tag: u32) -> Vec<u8> {
    Container {
        major: 5,
        program_type: 0xFFFF,
        binds: vec![("$Globals", 0, 0)],
        cbs: vec![Cb { name: "$Globals", size: 16, kind: 0, vars: vec![var("gain", 0, 16, true, 3, 1, 4)] }],
        program: vec![tag & !3],
        ..Container::default()
    }
    .build()
}

/// Writes an APE cache entry for `key`: its deps file and (unless `blob` is false) its blob.
fn write_ape_entry(dir: &Path, key: &ShaderVariantKey, deps: &ShaderDepsFile, code: &[u8], blob: bool) {
    let folder = dir.join(key.cache_folder());
    std::fs::create_dir_all(&folder).unwrap();
    let stem = format!("{}_{}_", key.entry_point(), key.profile());
    let deps_path = folder.join(format!("{stem}{}_deps.lz4", key.define_key().to_file_name()));
    std::fs::write(deps_path, container(&deps.serialize().unwrap())).unwrap();
    if blob {
        let mut payload = (code.len() as u32).to_le_bytes().to_vec();
        payload.extend_from_slice(code);
        std::fs::write(folder.join(format!("{stem}{}.lz4", deps.code_hash.to_file_name())), container(&payload)).unwrap();
    }
}

fn dep(path: &str, signature: CacheHash) -> ShaderDependency {
    ShaderDependency { path: path.into(), signature }
}

fn signature_of(path: &Path) -> CacheHash {
    seeded(&std::fs::read(path).unwrap())
}

fn ape_only() -> ShaderCachePolicy {
    ShaderCachePolicy::from_setting("ape-only")
}

#[test]
fn ap_rnd_27_a_core_variant_resolves_deps_then_blob() {
    let install = Install::new("rnd27-core");
    let key = ShaderVariantKey::new("gbuffer_lit.hlsl", ShaderStage::Pixel, ShaderDefine::parse_list(["TOOLSGFX 1", "USE_GPU_SKIN 1"]));
    let deps = ShaderDepsFile {
        root: dep("gbuffer_lit.hlsl", CacheHash([1; 16])),
        includes: vec![dep("toolsgfx\\globals.hlsl", CacheHash([2; 16]))],
        code_hash: CacheHash([7; 16]),
    };
    let code = dxbc(0x100);
    write_ape_entry(&install.paths().ape, &key, &deps, &code, true);
    let cache = install.cache(ShaderCachePolicy::default(), None);
    assert!(cache.contains(&key));
    let b = cache.load(&key).unwrap();
    assert_eq!(b.origin, ShaderOrigin::Ape);
    assert_eq!(b.dxbc, code);
    assert_eq!(b.define_key, key.define_key());
    assert_eq!(b.code_key, CacheHash([7; 16]));
    assert_eq!(b.deps, deps);
    assert!(b.sources.is_empty(), "a core shader records no source");
    assert_eq!(b.reflection().unwrap().constant_buffers[0].name, "$Globals");
    assert!(Arc::ptr_eq(&b, &cache.load(&key).unwrap()), "loaded binaries are memoised");
    assert_eq!(cache.enumerate_define_keys("GBUFFER_LIT.hlsl", ShaderStage::Pixel, None), vec![key.define_key()]);
}

#[test]
fn ap_data_85_the_blob_prefix_defers_to_the_containers_own_size() {
    let install = Install::new("data85-size");
    let key = ShaderVariantKey::new("code.hlsl", ShaderStage::Vertex, Vec::new());
    let deps = ShaderDepsFile { root: dep("code.hlsl", CacheHash::ZERO), includes: vec![], code_hash: CacheHash([3; 16]) };
    // The u32 prefix says more than the container holds after it; the container's field at 24 is used.
    let code = dxbc(0x200);
    let folder = install.paths().ape.join("code.hlsl");
    write_ape_entry(&install.paths().ape, &key, &deps, &code, false);
    let mut payload = 9999u32.to_le_bytes().to_vec();
    payload.extend_from_slice(&code);
    payload.extend_from_slice(&[0xAB; 12]);
    std::fs::write(folder.join(format!("vs_main_vs_5_0_{}.lz4", deps.code_hash.to_file_name())), container(&payload)).unwrap();
    let b = install.cache(ape_only(), None).load(&key).unwrap();
    assert_eq!(b.dxbc, code);
}

#[test]
fn ap_data_86_a_deps_file_without_its_blob_is_a_stale_entry() {
    let install = Install::new("data86-stale");
    let key = ShaderVariantKey::new("code.hlsl", ShaderStage::Pixel, Vec::new());
    let deps = ShaderDepsFile { root: dep("code.hlsl", CacheHash::ZERO), includes: vec![], code_hash: CacheHash([9; 16]) };
    write_ape_entry(&install.paths().ape, &key, &deps, &[], false);
    let err = install.cache(ShaderCachePolicy::default(), None).load(&key).unwrap_err();
    assert!(matches!(err, ShaderError::Miss { .. }));
    assert!(err.to_string().contains("stale cache entry"), "{err}");
}

#[test]
fn ap_rnd_27_a_miss_says_whether_ape_ever_compiled_the_source() {
    let install = Install::new("rnd27-miss");
    let cache = install.cache(ShaderCachePolicy::default(), None);
    let key = ShaderVariantKey::new("ToolsGfx/never.hlsl", ShaderStage::Pixel, vec![ShaderDefine::new("A", "1")]);
    let err = cache.load(&key).unwrap_err().to_string();
    assert!(err.contains("no cache folder 'never.hlsl'"), "{err}");
    assert!(err.starts_with("Shader variant never.hlsl:ps_main/ps_5_0 [A=1]"), "{err}");

    let other = ShaderVariantKey::new("never.hlsl", ShaderStage::Pixel, vec![ShaderDefine::new("B", "1")]);
    let deps = ShaderDepsFile { root: dep("never.hlsl", CacheHash::ZERO), includes: vec![], code_hash: CacheHash([1; 16]) };
    write_ape_entry(&install.paths().ape, &other, &deps, &dxbc(1), true);
    let err = install.cache(ShaderCachePolicy::default(), None).load(&key).unwrap_err().to_string();
    assert!(err.contains("(1 other ps_main/ps_5_0 variant(s) exist in 'never.hlsl')"), "{err}");
    assert!(err.contains("or check the define order"), "{err}");
}

/// Apex.Shots `shader-compile`: compile on a miss, recompile on an edit, errors that say why.
#[test]
fn ap_rnd_28_a_custom_source_compiles_on_a_miss_and_recompiles_on_an_edit() {
    let install = Install::new("rnd28-compile");
    let compiler = Arc::new(FakeCompiler::default());
    let dynamic: Arc<dyn ShaderCompiler> = compiler.clone();
    let key = ShaderVariantKey::new("test/solid.hlsl", ShaderStage::Pixel, ShaderDefine::parse_list(["TOOLSGFX 1", "USE_OIT"]));
    let shader = install.source("test\\solid.hlsl");
    let tint = install.source("Include\\Tint.hlsl");
    let original = std::fs::read_to_string(&shader).unwrap();

    let cache = install.cache(ShaderCachePolicy::default(), Some(dynamic.clone()));
    let first = cache.load(&key).unwrap();
    assert_eq!(first.origin, ShaderOrigin::ApexCompiled, "a variant APE never built is compiled from shaders_stable_toolsgfx");
    assert!(first.reflection().unwrap().find_constant_buffer("$Globals").is_some());
    let macros: Vec<String> = compiler.last_macros.lock().unwrap().iter().map(ToString::to_string).collect();
    assert_eq!(
        macros,
        [
            "TOOLSGFX=1",
            "USING_HLSL=1",
            "IS_VERTEX_SHADER=0",
            "IS_PIXEL_SHADER=1",
            "IS_GEOMETRY_SHADER=0",
            "IS_COMPUTE_SHADER=0",
            "IS_HULL_SHADER=0",
            "IS_DOMAIN_SHADER=0",
            "TOOLSGFX=1",
            "USE_OIT=1"
        ],
        "APE's implicit macros, then the variant's defines"
    );
    assert_eq!(*compiler.last_call.lock().unwrap(), ("ps_main".to_owned(), "ps_5_0".to_owned(), COMPILE_FLAGS));
    assert_eq!(COMPILE_FLAGS, 8, "PACK_MATRIX_ROW_MAJOR");
    let names: Vec<String> = first.sources.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["solid.hlsl", "Tint.hlsl"], "the source and its include are recorded for whoever keeps what it built");
    assert!(first.deps_path.starts_with(&install.paths().apex) && first.deps_path.is_file() && first.blob_path.is_file());
    assert_eq!(first.deps.root.path, "test\\solid.hlsl");
    assert_eq!(first.deps.includes, vec![dep("Include\\Tint.hlsl", signature_of(&tint))], "APE's _deps layout");
    assert!(!install.paths().ape.exists(), "nothing is written to APE's cache");
    assert!(Arc::ptr_eq(&first, &cache.load(&key).unwrap()), "the same load again is the memoised binary");
    assert_eq!(compiler.compiles.load(Ordering::SeqCst), 1);

    let fresh = install.cache(ShaderCachePolicy::default(), Some(dynamic.clone())).load(&key).unwrap();
    assert_eq!(fresh.origin, ShaderOrigin::ApexCache, "a new session reads it back from Apex's cache");
    assert_eq!((fresh.code_key, &fresh.dxbc), (first.code_key, &first.dxbc));

    std::fs::write(&shader, original.replace("Tint() * gain;", "Tint() * gain * 0.5;")).unwrap();
    touch(&shader, 5);
    let edited = cache.load(&key).unwrap();
    assert_eq!(edited.origin, ShaderOrigin::ApexCompiled, "an edit to the source recompiles on the next load");
    assert_ne!(edited.code_key, first.code_key);
    std::fs::write(&tint, "float4 Tint() { return float4(0, 1, 0, 1); }\n").unwrap();
    touch(&tint, 6);
    let include = cache.load(&key).unwrap();
    assert_ne!(include.code_key, edited.code_key, "an edit to an include recompiles too");

    std::fs::write(&tint, "float4 Tint() { return float4(1, 0, 0, 1); }\n").unwrap();
    std::fs::write(&shader, &original).unwrap();
    touch(&shader, 7);
    touch(&tint, 8);
    let reverted = install.cache(ShaderCachePolicy::default(), Some(dynamic.clone())).load(&key).unwrap();
    assert_eq!(reverted.code_key, first.code_key, "undoing the edits finds the first build (blobs are named by their sources)");
    assert_eq!(reverted.origin, ShaderOrigin::ApexCache);

    std::fs::write(&shader, original.replace("Tint() * gain;", "Tint() * undefinedThing;")).unwrap();
    touch(&shader, 9);
    let err = cache.load(&key).unwrap_err();
    let ShaderError::Compile { message, files, .. } = &err else { panic!("a compile error: {err}") };
    assert!(files.iter().any(|f| f.ends_with("solid.hlsl")), "a failed compile names its files, so fixing one reloads");
    for part in ["test/solid.hlsl", "ps_main/ps_5_0", "solid.hlsl(", "undefinedThing"] {
        assert!(message.contains(part), "the error names the source, variant, line and message: {message}");
    }
    assert!(!message.contains(&install.paths().sources.display().to_string()), "the include root is cut from the log");

    std::fs::write(&shader, &original).unwrap();
    touch(&shader, 10);
    let no_compile = ShaderCache::new(
        ShaderCachePaths::for_install(&install.root, &install.root.join("apex-cache-2")),
        ape_only(),
        Some(dynamic.clone()),
    );
    assert!(matches!(no_compile.load(&key), Err(ShaderError::Miss { .. })), "ape-only never compiles");
    let core = ShaderVariantKey::new("gbuffer_lit.hlsl", ShaderStage::Pixel, Vec::new());
    assert!(matches!(cache.load(&core), Err(ShaderError::Miss { .. })), "a core shader with no source is still a plain miss");
}

#[test]
fn ap_rnd_28_includes_resolve_from_the_including_folder_then_the_root() {
    let install = Install::new("rnd28-includes");
    let compiler: Arc<dyn ShaderCompiler> = Arc::new(FakeCompiler::default());
    let key = ShaderVariantKey::new("test/nested.hlsl", ShaderStage::Pixel, Vec::new());
    let b = install.cache(ShaderCachePolicy::default(), Some(compiler)).load(&key).unwrap();
    let paths: Vec<&str> = b.deps.includes.iter().map(|d| d.path.as_str()).collect();
    assert_eq!(paths, ["test\\local.h", "Include\\Tint.hlsl"]);
}

#[test]
fn ap_rnd_28_compiler_warnings_are_kept() {
    let install = Install::new("rnd28-warnings");
    let shader = install.source("test\\solid.hlsl");
    let text = std::fs::read_to_string(&shader).unwrap();
    std::fs::write(&shader, format!("// warnme\n{text}")).unwrap();
    let compiler: Arc<dyn ShaderCompiler> = Arc::new(FakeCompiler::default());
    let key = ShaderVariantKey::new("test/solid.hlsl", ShaderStage::Pixel, Vec::new());
    let b = install.cache(ShaderCachePolicy::default(), Some(compiler)).load(&key).unwrap();
    let w = b.compile_warnings.as_deref().unwrap();
    assert!(w.starts_with("test\\solid.hlsl(2,5): warning X3206"), "{w}");
}

#[test]
fn ap_data_86_apes_build_of_a_custom_source_is_used_only_while_current() {
    let install = Install::new("data86-ape-custom");
    let compiler = Arc::new(FakeCompiler::default());
    let dynamic: Arc<dyn ShaderCompiler> = compiler.clone();
    let key = ShaderVariantKey::new("test/solid.hlsl", ShaderStage::Pixel, Vec::new());
    let shader = install.source("test\\solid.hlsl");
    let deps = ShaderDepsFile {
        root: dep("test\\solid.hlsl", signature_of(&shader)),
        includes: vec![dep("Include\\Tint.hlsl", signature_of(&install.source("Include\\Tint.hlsl")))],
        code_hash: CacheHash([5; 16]),
    };
    let code = dxbc(0x500);
    write_ape_entry(&install.paths().ape, &key, &deps, &code, true);
    let cache = install.cache(ShaderCachePolicy::default(), Some(dynamic.clone()));
    let b = cache.load(&key).unwrap();
    assert_eq!((b.origin, &b.dxbc), (ShaderOrigin::Ape, &code), "APE's build while every file it names is unchanged");
    assert_eq!(b.sources.len(), 2, "a rebuildable APE build is watched like a compiled one");
    assert_eq!(compiler.compiles.load(Ordering::SeqCst), 0);

    std::fs::write(&shader, std::fs::read_to_string(&shader).unwrap() + "// edited\n").unwrap();
    let b = cache.load(&key).unwrap();
    assert_eq!(b.origin, ShaderOrigin::ApexCompiled, "an edit makes APE's build stale and recompiles");

    // A build whose includes aren't shipped can't be redone here: it stays authoritative.
    let lit = ShaderVariantKey::new("test/solid.hlsl", ShaderStage::Pixel, vec![ShaderDefine::new("DIAMONDS", "1")]);
    let deps = ShaderDepsFile {
        root: dep("test\\solid.hlsl", CacheHash([0xEE; 16])),
        includes: vec![dep("core\\not_shipped.hlsl", CacheHash([1; 16]))],
        code_hash: CacheHash([6; 16]),
    };
    write_ape_entry(&install.paths().ape, &lit, &deps, &code, true);
    let b = cache.load(&lit).unwrap();
    assert_eq!(b.origin, ShaderOrigin::Ape);
    assert!(b.sources.is_empty());
}

#[test]
fn ap_rnd_28_without_a_compiler_a_custom_miss_is_a_miss() {
    let install = Install::new("rnd28-no-compiler");
    let key = ShaderVariantKey::new("test/solid.hlsl", ShaderStage::Pixel, Vec::new());
    let err = install.cache(ShaderCachePolicy::default(), None).load(&key).unwrap_err().to_string();
    assert!(err.ends_with("is not cached and there is no shader compiler."), "{err}");
    let err = install.cache(ape_only(), None).load(&key).unwrap_err().to_string();
    assert!(err.ends_with("and compiling is off (APEX_TOOLSGFX_CACHE)."), "{err}");
}

#[test]
fn ap_rnd_28_concurrent_loads_compile_once() {
    let install = Install::new("rnd28-threads");
    let compiler = Arc::new(FakeCompiler::default());
    let dynamic: Arc<dyn ShaderCompiler> = compiler.clone();
    let cache = install.cache(ShaderCachePolicy::default(), Some(dynamic));
    let key = ShaderVariantKey::new("test/solid.hlsl", ShaderStage::Pixel, Vec::new());
    let loaded: Vec<_> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..8).map(|_| s.spawn(|| cache.load(&key).unwrap())).collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(compiler.compiles.load(Ordering::SeqCst), 1);
    assert!(loaded.iter().all(|b| Arc::ptr_eq(b, &loaded[0])));
}

#[test]
fn ap_rnd_29_cache_policy_settings() {
    let p = ShaderCachePolicy::from_setting;
    assert_eq!(p(""), ShaderCachePolicy { use_ape_cache: true, use_apex_cache: true, compile_missing: true });
    assert_eq!(p(" APEX-ONLY "), ShaderCachePolicy { use_ape_cache: false, use_apex_cache: true, compile_missing: true });
    assert_eq!(p("ape-only"), ShaderCachePolicy { use_ape_cache: true, use_apex_cache: false, compile_missing: false });
    assert_eq!(p("no-apex-cache"), ShaderCachePolicy { use_ape_cache: true, use_apex_cache: false, compile_missing: true });
}

#[test]
fn ap_rnd_29_apex_only_ignores_apes_build() {
    let install = Install::new("rnd29-apex-only");
    let key = ShaderVariantKey::new("test/solid.hlsl", ShaderStage::Pixel, Vec::new());
    let shader = install.source("test\\solid.hlsl");
    let deps = ShaderDepsFile {
        root: dep("test\\solid.hlsl", signature_of(&shader)),
        includes: vec![dep("Include\\Tint.hlsl", signature_of(&install.source("Include\\Tint.hlsl")))],
        code_hash: CacheHash([5; 16]),
    };
    write_ape_entry(&install.paths().ape, &key, &deps, &dxbc(1), true);
    let compiler: Arc<dyn ShaderCompiler> = Arc::new(FakeCompiler::default());
    let b = install.cache(ShaderCachePolicy::from_setting("apex-only"), Some(compiler)).load(&key).unwrap();
    assert_eq!(b.origin, ShaderOrigin::ApexCompiled);
}
