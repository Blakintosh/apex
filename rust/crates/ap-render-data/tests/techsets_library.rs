//! Loading techsetdefs (AP-DATA-88 to 91, AP-DATA-95, AP-RND-24): the library and its include rules, the
//! preprocessor, the grammar, techniques and their shader variants, compiled states, and the material editor's
//! categories and tweaks, over synthetic techsetdefs.

#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used, reason = "a test fails by panicking")]


mod techsets_support;

use std::path::PathBuf;

use ap_render_data::shaders::ShaderStage;
use ap_render_data::techsets::{
    BlendFactor, ComparisonFunction, CullMode, ElementBody, FillMode, ImageClass, MaterialElementKind, MaterialType,
    PolygonOffset, StencilOperation, TechsetdefLibrary, ToolsGfxTechnique, depth_bias,
};
use techsets_support::{fixtures, scratch};

fn library() -> TechsetdefLibrary {
    TechsetdefLibrary::new(&fixtures().join("techsets")).unwrap()
}

/// A techsetdef tree of the given files in a scratch folder.
fn tree(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = scratch(name);
    for (path, text) in files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    root
}

fn defines(t: &ap_render_data::techsets::TechniqueStage) -> Vec<String> {
    t.defines.iter().map(ToString::to_string).collect()
}

#[test]
fn ap_data_88_the_library_indexes_techsetdefs_and_csdefs() {
    let lib = library();
    let names: Vec<String> =
        lib.files().iter().map(|f| f.strip_prefix(lib.root()).unwrap().to_string_lossy().replace('\\', "/")).collect();
    assert_eq!(
        names,
        [
            "compute/blur_test.csdef",
            "decal/decal_test.techsetdef",
            "geometry/lit_test.techsetdef",
            "geometry/unlit_test.techsetdef",
            "include/color_base.techsetdef",
            "include/shaders.techsetdef",
            "renderFlags.techsetdef",
            "state.techsetdef"
        ]
    );
    assert!(lib.contains("LIT_TEST") && lib.contains(" lit_test.techsetdef ") && lib.contains("blur_test"));
    assert!(!lib.contains("nothing"));
    let err = lib.load("nothing", MaterialType::None).unwrap_err().to_string();
    assert!(err.starts_with("No techsetdef named 'nothing' under "), "{err}");
    assert!(TechsetdefLibrary::new(&fixtures().join("missing")).unwrap_err().to_string().starts_with("Techsetdef directory not found"));
}

#[test]
fn ap_data_88_includes_resolve_include_folder_first_then_root_then_subfolders() {
    let root = tree(
        "data88-includes",
        &[
            ("include/shared.techsetdef", "float1( \"fromInclude\" ) { value = \"1\" }\n"),
            ("shared.techsetdef", "float1( \"fromRoot\" ) { value = \"1\" }\n"),
            ("other/only_here.techsetdef", "float1( \"fromSub\" ) { value = \"1\" }\n"),
            ("types/neighbour.techsetdef", "float1( \"fromNeighbour\" ) { value = \"1\" }\n"),
            (
                "types/main.techsetdef",
                "#include \"shared\"\n#include \"only_here.techsetdef\"\n#include \"neighbour\"\n#include \"shared\"\n#include <missing>\nGlobals() { category = \"Test\" }\n",
            ),
        ],
    );
    let lib = TechsetdefLibrary::new(&root).unwrap();
    let t = lib.load("main", MaterialType::None).unwrap();
    let names: Vec<&str> = t.elements.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["fromInclude", "fromSub", "fromNeighbour"], "include/ wins; each file once");
    let files: Vec<String> = t.files.iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(files, ["main.techsetdef", "shared.techsetdef", "only_here.techsetdef", "neighbour.techsetdef"]);
    assert!(t.files[1].parent().unwrap().ends_with("include"));
    assert_eq!(t.warnings(), ["main.techsetdef: unresolved #include \"missing\""]);
}

#[test]
fn ap_data_88_the_preprocessor_compares_strings_and_undefined_names_are_empty() {
    let text = r#"
#define LOCAL "yes"
#define BARE
#if TOOLSGFX == "1" && !defined( PLAT_ORBIS )
float1( "toolsgfx" ) { value = "1" }
#endif
#if PLAT_ORBIS == "1"
float1( "orbis" ) { value = "1" }
#elif LOCAL == "yes" // a comment
float1( "local" ) { value = "1" }
#else
float1( "else" ) { value = "1" }
#endif
#ifdef BARE
#if BARE
float1( "bare" ) { value = "1" }
#endif
#endif
#ifndef USE_GPU_SKIN
float1( "rigid" ) { value = "1" }
#else
float1( "skinned" ) { value = "1" }
#endif
#if (USE_VERTEX_COLOR == "1" || 0) && USE_GPU_SKIN != "1"
float1( "world" ) { value = "1" }
#endif
#endif
#pragma once
#if 1
"#;
    let root = tree("data88-preprocessor", &[("types/pp.techsetdef", text)]);
    let lib = TechsetdefLibrary::new(&root).unwrap();
    let names = |mt| -> Vec<String> { lib.load("pp", mt).unwrap().elements.iter().map(|e| e.name.clone()).collect() };
    assert_eq!(names(MaterialType::None), ["toolsgfx", "local", "bare", "rigid"]);
    assert_eq!(names(MaterialType::Model), ["toolsgfx", "local", "bare", "skinned"], "mc/ defines USE_GPU_SKIN 1");
    assert_eq!(names(MaterialType::World), ["toolsgfx", "local", "bare", "skinned", "world"], "wc/ defines USE_GPU_SKIN 0");
    let w = lib.load("pp", MaterialType::None).unwrap().warnings();
    assert_eq!(w, ["pp.techsetdef: stray #endif", "pp.techsetdef: unknown directive '#pragma once'", "pp.techsetdef: unterminated #if"]);
}

#[test]
fn ap_data_89_grammar_inheritance_appends_patches_and_redeclarations() {
    let lib = library();
    let t = lib.load("lit_test", MaterialType::None).unwrap();
    let lit = t.technique("lit").unwrap();
    assert_eq!(lit.parent.as_deref(), Some("gbuffer"));
    let tech_defines: Vec<String> = lit.technique_defines.iter().map(ToString::to_string).collect();
    assert_eq!(tech_defines, ["BASE=1", "GBUFFER=1", "LIT=1", "PATCHED=1"], "parent first, then +=, then the patch");
    assert!(t.technique("gbuffer").is_none(), "a TechniqueTemplate is not a technique");
    // The skinned redeclaration of vs_test wins for mc/.
    let mc = lib.load("lit_test", MaterialType::Model).unwrap();
    assert_eq!(defines(&mc.technique("lit").unwrap().stages[0])[..2], ["VS_DECL=1".to_owned(), "SKINNED=1".to_owned()]);
    assert!(t.warnings().is_empty(), "{:?}", t.warnings());

    let root = tree(
        "data89-grammar",
        &[(
            "types/g.techsetdef",
            "float1( \"a\" ) { value = \"1\" }\nfloat1( \"a\" ) { value = \"2\" }\nfloat1( \"b\" ).value = \"3\"\nfloat1( \"c\" ) : \"nobody\" { value = \"4\" }\nbroken( \"x\" { }\nfloat1( \"d\" ) { value = \"5\" }\n",
        )],
    );
    let lib = TechsetdefLibrary::new(&root).unwrap();
    let t = lib.load("g", MaterialType::None).unwrap();
    let consts: Vec<(&str, &str)> =
        t.elements.iter().map(|e| (e.name.as_str(), e.as_constant().unwrap().expression_template.as_str())).collect();
    assert_eq!(consts, [("a", "\"2\""), ("c", "\"4\""), ("d", "\"5\"")], "the last declaration wins; a bad element is skipped");
    let w = t.warnings();
    assert_eq!(w.len(), 3, "{w:?}");
    assert_eq!(w[0], "g.techsetdef: parse error line 5: expected ',' or ')', got '{'");
    assert_eq!(w[1], "float1(\"b\").value: patch target not declared");
    assert_eq!(w[2], "float1(\"c\"): parent \"nobody\" not found");
}

#[test]
fn ap_data_90_stages_carry_the_full_define_list_in_apes_order() {
    let lib = library();
    let t = lib.load("lit_test", MaterialType::World).unwrap();
    let lit = t.technique("lit").unwrap();
    assert_eq!(lit.slot, Some(ToolsGfxTechnique::Lit));
    let vs = lit.stage(ShaderStage::Vertex).unwrap();
    assert_eq!((vs.key.as_str(), vs.entry_point.as_str(), vs.target.as_str()), ("vs", "vs_main", "vs_5_0"));
    assert_eq!((vs.decl_name.as_deref(), vs.vertex_decl.as_deref(), vs.source.as_str()), (Some("vs_test"), Some("generic"), "test_lit.hlsl"));
    assert_eq!(
        defines(vs),
        [
            "VS_DECL=1",
            "TOOLSGFX=1",
            "RECEIVE_ONLY_STATIC_FORWARD_DECALS=1",
            "USE_GPU_SKIN=0",
            "USE_SIEGE_SKINNING=0",
            "USE_VERTEX_COLOR=1",
            "BASE=1",
            "GBUFFER=1",
            "LIT=1",
            "PATCHED=1"
        ],
        "stage declaration (wc/ is not skinned), TOOLSGFX, the material type, then the technique"
    );
    let ps = lit.stage(ShaderStage::Pixel).unwrap();
    assert_eq!(ps.decl_name.as_deref(), Some("ps_test"), "an inline declaration names its parent");
    assert_eq!(defines(ps)[0], "PS_LIT=1");
    let key = ps.variant_key();
    assert_eq!((key.entry_point(), key.profile(), key.cache_folder().as_str()), ("ps_main", "ps_5_0", "test_lit.hlsl"));

    let oit = t.technique("oit").unwrap();
    let keys: Vec<(&str, &str, &str)> =
        oit.stages.iter().map(|s| (s.key.as_str(), s.entry_point.as_str(), s.source.as_str())).collect();
    assert_eq!(
        keys,
        [("vs", "vs_main", "test_lit.hlsl"), ("ls", "ls_main", "test_lit.hlsl"), ("hs", "hs_main", "test_tess.hlsl"), ("ps", "ps_main", "test_lit.hlsl")],
        "stages in key order: the parent's vs and ps, the technique's own ls and hs"
    );
    assert_eq!(oit.stages[1].stage, ShaderStage::Vertex, "ls is the tessellated vertex shader");
    assert_eq!(t.technique("custom pass").unwrap().slot, None);

    let unlit = lib.load("unlit_test", MaterialType::None).unwrap();
    assert_eq!(unlit.technique_for(ToolsGfxTechnique::Browser).unwrap().name, "unlit", "browser falls back to unlit");
    assert!(t.technique_for(ToolsGfxTechnique::Browser).is_none());
    let blur = lib.load("blur_test", MaterialType::None).unwrap();
    assert_eq!(blur.techniques[0].stages[0].stage, ShaderStage::Compute);
    let names: Vec<&str> = [ToolsGfxTechnique::DepthPrepass, ToolsGfxTechnique::BuildShadowmapDepthLayered, ToolsGfxTechnique::TriDensity]
        .iter()
        .map(|t| t.name())
        .collect();
    assert_eq!(names, ["depth prepass", "build shadowmap depth layered", "tri density"]);
    assert_eq!(ToolsGfxTechnique::from_name("Lit"), None, "slot names are exact");
}

#[test]
fn ap_data_90_material_type_prefixes() {
    assert_eq!(MaterialType::from_prefix("mc"), Some(MaterialType::Model));
    assert_eq!(MaterialType::from_prefix(" MCS/ "), Some(MaterialType::ModelSiege));
    assert_eq!(MaterialType::from_prefix(""), Some(MaterialType::None));
    assert_eq!(MaterialType::from_prefix("zz/"), None);
    let all: Vec<&str> = MaterialType::ALL.iter().map(|t| t.prefix()).collect();
    assert_eq!(all, ["", "mc/", "mcs/", "wc/", "vd/", "vdd/", "ei/", "el/", "ec/"]);
    let d: Vec<String> = MaterialType::DynamicVolumeDecal.defines().iter().map(ToString::to_string).collect();
    assert_eq!(d, ["MTL_TYPE_VOL_DECAL=1", "MTL_TYPE_DYN_VOL_DECAL=1", "USE_VERTEX_COLOR=1"]);
}

#[test]
fn ap_data_91_globals_and_render_flags() {
    let lib = library();
    let g = &lib.load("lit_test", MaterialType::None).unwrap().globals;
    assert_eq!((g.category.as_deref(), g.display_name.as_deref(), g.render_flags_name.as_deref()), (Some("Geometry"), Some("Lit (test)"), Some("opaque")));
    assert_eq!(g.render_flags.0, 0x2 | 0x4 | 0x100 | 0x100000, "isGbuffer, isOpaque, castsShadows, platformPC (keys ignore case)");
    assert_eq!(g.available_prefixes, [MaterialType::Model, MaterialType::World]);
    let d = &lib.load("decal_test", MaterialType::None).unwrap().globals;
    assert_eq!(d.render_flags.0, 0x2 | 0x8 | 0x100 | 0x100000, "inherited flags, isOpaque turned off, isDecal on");
    assert!(d.deprecated && !d.game_only && !d.radiant_only);

    let root = tree(
        "data91-flags",
        &[(
            "types/f.techsetdef",
            "RenderFlags( \"x\" ) { isSky = \"1\" madeUp = \"1\" 64 = \"true\" }\nGlobals() { renderFlags = \"x\" availablePrefixes = \"mc/  zz/\" }\n",
        )],
    );
    let t = TechsetdefLibrary::new(&root).unwrap().load("f", MaterialType::None).unwrap();
    assert_eq!(t.globals.render_flags.0, 0x80 | 0x40, "a number is a flag value, as Enum.TryParse reads it");
    assert_eq!(t.globals.available_prefixes, [MaterialType::Model]);
    assert_eq!(t.warnings(), ["RenderFlags 'x': unknown flag 'madeUp'", "Globals: unknown prefix 'zz/'"]);
}

#[test]
fn ap_data_95_states_compile_to_d3d11_descriptions() {
    let lib = library();
    let t = lib.load("lit_test", MaterialType::None).unwrap();
    let opaque = t.technique("lit").unwrap().state.clone().unwrap();
    assert_eq!(opaque.name, "opaque");
    let ds = opaque.depth_stencil;
    assert!(ds.depth_enable && ds.depth_write && !ds.stencil_enable);
    assert_eq!(ds.depth_function, ComparisonFunction::GreaterEqual, "lessequal is reversed Z's GreaterEqual");
    assert_eq!((opaque.rasterizer.cull_mode, opaque.rasterizer.fill_mode), (CullMode::Back, FillMode::Solid));
    assert!(opaque.rasterizer.scissor_enable && opaque.rasterizer.depth_clip_enable && !opaque.rasterizer.front_counter_clockwise);
    assert!(!opaque.is_blending() && !opaque.blend.independent_blend);
    assert_eq!(opaque.stencil_ref, 255);

    let tr = t.technique("oit").unwrap().state.clone().unwrap();
    assert!(tr.is_blending() && tr.blend.independent_blend && !tr.depth_stencil.depth_write);
    let rt0 = tr.blend.render_targets[0];
    assert_eq!((rt0.src_blend, rt0.dest_blend, rt0.src_blend_alpha, rt0.dest_blend_alpha), (BlendFactor::SrcAlpha, BlendFactor::InvSrcAlpha, BlendFactor::One, BlendFactor::Zero));
    assert_eq!(rt0.write_mask, 7, "rgb");
    let rt1 = tr.blend.render_targets[1];
    assert_eq!((rt1.src_blend, rt1.dest_blend, rt1.write_mask), (BlendFactor::One, BlendFactor::One, 15), "blendState1 overrides target 1");
    assert_eq!(tr.blend.render_targets[7], rt0);
    assert_eq!(tr.rasterizer.cull_mode, CullMode::None);

    let wire = t.technique("wireframe").unwrap();
    assert_eq!(wire.state_name.as_deref(), Some("wireframe"), "an inline state takes the technique's name");
    let ws = wire.state.clone().unwrap();
    assert_eq!((ws.rasterizer.fill_mode, ws.rasterizer.cull_mode), (FillMode::Wireframe, CullMode::Front));
    assert!(ws.depth_stencil.depth_write, "inherited from opaque");

    let decal = lib.load("decal_test", MaterialType::None).unwrap();
    let d = decal.technique("gbuffer").unwrap().state.clone().unwrap();
    assert_eq!(d.polygon_offset, PolygonOffset::StaticDecal);
    assert_eq!((d.rasterizer.depth_bias, d.rasterizer.slope_scaled_depth_bias, d.rasterizer.depth_bias_clamp), (250, 2.0, 1e-6));
    assert!(d.depth_stencil.depth_enable && !d.depth_stencil.depth_write);
    assert_eq!(d.depth_stencil.depth_function, ComparisonFunction::Greater);
    assert!(d.depth_stencil.stencil_enable);
    let f = d.depth_stencil.front_face;
    assert_eq!((f.fail_op, f.depth_fail_op, f.pass_op, f.function), (StencilOperation::Keep, StencilOperation::Keep, StencilOperation::Replace, ComparisonFunction::Always));
    assert_eq!(d.depth_stencil.back_face, f, "one stencil word for both faces");
    assert_eq!(d.stencil_ref, 128);
    assert_eq!(depth_bias(PolygonOffset::Shadowmap), (-4, -4.0, -0.1));
    assert_eq!(depth_bias(PolygonOffset::WeaponImpact), (500, 4.0, 2e-6));
    assert_eq!(depth_bias(PolygonOffset::Tools), (-250, -2.0, -1e-6));
    assert!(t.state("opaque").is_some() && t.state("nothing").is_none());

    let root = tree(
        "data95-warnings",
        &[(
            "types/s.techsetdef",
            "State( \"s\" ) { depthTest = \"sometimes\" cull = \"Sideways\" polygonOffset = \"wobble\" blendState = \"missing\" }\nTechnique( \"lit\" ) { state = \"s\" }\nTechnique( \"oit\" ) { state = \"nope\" }\n",
        )],
    );
    let t = TechsetdefLibrary::new(&root).unwrap().load("s", MaterialType::None).unwrap();
    assert_eq!(
        t.warnings(),
        [
            "BlendState 'missing' not found",
            "unknown compare function 'sometimes'",
            "state 's': unknown cull 'sideways'",
            "unknown polygonOffset 'wobble'",
            "Technique 'oit': State 'nope' not found"
        ]
    );
}

#[test]
fn ap_data_91_elements_and_their_gdt_bindings() {
    let lib = library();
    let t = lib.load("lit_test", MaterialType::None).unwrap();
    let names: Vec<(&str, MaterialElementKind)> = t.elements.iter().map(|e| (e.name.as_str(), e.kind)).collect();
    assert_eq!(
        names,
        [
            ("colorMap", MaterialElementKind::Texture),
            ("colorSampler", MaterialElementKind::Sampler),
            ("colorTint", MaterialElementKind::Color),
            ("normalMap", MaterialElementKind::Texture),
            ("glossRange", MaterialElementKind::Float2),
            ("detailScale", MaterialElementKind::Float1),
            ("detail", MaterialElementKind::Float4),
            ("emissiveSampler", MaterialElementKind::Sampler)
        ],
        "declaration order, then samplers declared inside a stage"
    );
    let color = t.element("colorMap").unwrap().as_texture().unwrap();
    assert_eq!(color.image.as_ref().map(|b| (b.field.as_str(), b.default.as_deref())), Some(("colorMap", Some("$white_diffuse"))));
    assert_eq!(color.classes, [ImageClass::Color]);
    assert_eq!(color.usage.as_deref(), Some("Color"));
    let normal = t.element("normalMap").unwrap();
    assert_eq!(normal.as_texture().unwrap().classes, [ImageClass::Normal]);
    assert_eq!(normal.gdt_bindings[0].field, "normalMap", "the block form: Image() {{ map = ... }}");
    let sampler = t.element("colorSampler").unwrap();
    let fields: Vec<&str> = sampler.gdt_bindings.iter().map(|b| b.field.as_str()).collect();
    assert_eq!(fields, ["tileColor", "filterColor"]);
    let gloss = t.element("glossRange").unwrap();
    let b: Vec<(&str, Option<&str>)> = gloss.gdt_bindings.iter().map(|b| (b.field.as_str(), b.default.as_deref())).collect();
    assert_eq!(b, [("glossRangeMin", Some("0")), ("glossRangeMax", Some("1"))], "references inside quoted expressions too");
    assert_eq!(gloss.as_constant().unwrap().expression_template, "x = <glossRangeMin, 0>, y = \"<glossRangeMax, 1> * 2\"");
    assert_eq!(t.element("colorTint").unwrap().as_constant().unwrap().expression_template, "<colorTint, \"1 1 1 1\">");
    assert!(matches!(t.element("emissiveSampler").unwrap().body, ElementBody::Sampler(_)));
    assert_eq!(ImageClass::from_semantic(" One Channel "), Some(ImageClass::Scalar));
    assert_eq!(ImageClass::from_semantic("LutTpage").map(ImageClass::cache_token), Some("lut"));
    assert_eq!(ImageClass::from_semantic("unknown"), None);
}

#[test]
fn ap_data_91_categories_types_and_tweaks() {
    let lib = library();
    assert_eq!(lib.material_categories().unwrap(), ["Decal", "Geometry"], "include/ and root files are not material types");
    assert_eq!(lib.material_types_in(" geometry ").unwrap(), ["lit_test", "unlit_test"]);
    assert!(lib.material_types_in("Effect").unwrap().is_empty());
    assert!(lib.is_material_type("LIT_TEST").unwrap() && !lib.is_material_type("color_base").unwrap());
    assert_eq!(lib.category_of("decal_test").unwrap().as_deref(), Some("Decal"));

    let tweaks = lib.tweaks_of("lit_test").unwrap();
    type Row<'a> = (&'a str, &'a str, Option<&'a str>, f64, Vec<&'a str>);
    let rows: Vec<Row<'_>> = tweaks
        .iter()
        .map(|t| (t.element.as_str(), t.category.as_str(), t.title.as_deref(), t.sort_index, t.fields.iter().map(String::as_str).collect()))
        .collect();
    assert_eq!(
        rows,
        [
            ("colorMap", "Color", Some("Color Map"), 0.0, vec!["colorMap"]),
            ("colorSampler", "Color", None, 1.0, vec!["tileColor", "filterColor"]),
            ("colorTint", "Color", Some("Color Tint"), 3.0, vec!["colorTint"]),
            ("normalMap", "Normal", Some("Normal Map"), 10.0, vec!["normalMap"]),
            ("glossRange", "Surface.Gloss", Some("Gloss Range"), 20.0, vec!["glossRangeMin", "glossRangeMax"])
        ]
    );
    assert_eq!(tweaks[2].defaults, ["1 1 1 1"]);
    let r = tweaks[4].range.unwrap();
    assert_eq!((r.min, r.max, r.step), (0.0, 1.0, 0.01));
    assert!(lib.tweaks_of("color_base").unwrap().is_empty(), "not a material type");

    // The every-type layout: colorMap is laid out by the two types that include color_base, against decal_test's one.
    let union = lib.tweak_union().unwrap();
    let color = &union.iter().find(|(f, _)| f == "colorMap").unwrap().1;
    assert_eq!((color.category.as_str(), color.title.as_deref()), ("Color", Some("Color Map")));
    let filter = &union.iter().find(|(f, _)| f == "filterColor").unwrap().1;
    assert_eq!(filter.sort_index, 2.0, "a sampler's second field takes the next index");
    assert!(union.iter().any(|(f, t)| f == "decalMap" && t.category == "Decal"));
}

/// APE's `AddTechsetdefMaterialEntries`: which tweak lays out a field that several elements read, and which default
/// each component takes.
#[test]
fn a_field_belongs_to_the_tweak_ape_shows_it_by() {
    let root = tree(
        "tweak-owners",
        &[(
            "types/layers.techsetdef",
            r#"Globals() { category = "Geometry" }
Texture( "emissiveMap" ) { image = Image( <colorMap00> ) tweak = Tweak( "Emissive", "Emissive Map", "0" ) }
Texture( "emissiveMap1" ) : "emissiveMap" { tweak = Tweak( "Layer1", "Emissive Map", "10" ) }
Texture( "emissiveMap2" ) { image = Image( <colorMap01> ) tweak = Tweak( "Layer2", "Emissive Map", "10" ) }
float2( "scale" ) { x = <cg00_x> y = <cg00_y> tweak = Tweak() { category = "Layer1" title = "Scale" sortindex = "20" default = "1.0", "0.17" } }
float1( "scaleX" ) { x = <cg00_x> tweak = Tweak() { category = "Layer2" title = "Scale X" sortindex = "30" default = "3.0" } }
float2( "zoom" ) { x = "1" y = <cg00_z> tweak = Tweak() { category = "Layer2" title = "Zoom" sortindex = "40" default = "5", "6" } }
float2( "same" ) { x = <cg01_x> y = <cg01_y> tweak = Tweak() { category = "Layer2" title = "Same" sortindex = "50" default = "7" } }
"#,
        )],
    );
    let tweaks = TechsetdefLibrary::new(&root).unwrap().tweaks_of("layers").unwrap();
    let rows: Vec<(&str, String, String)> =
        tweaks.iter().map(|t| (t.element.as_str(), t.fields.join(" "), t.defaults.join(" "))).collect();
    let want = [
        // The last texture to read a map lays it out, so Emissive keeps nothing and Layer1 comes before Layer2.
        ("emissiveMap1", "colorMap00", ""),
        ("emissiveMap2", "colorMap01", ""),
        // The first number element keeps a field, and every float1 comes before any float2.
        ("scale", "cg00_y", "0.17"),
        ("scaleX", "cg00_x", "3.0"),
        ("zoom", "cg00_z", "6"),
        ("same", "cg01_x cg01_y", "7 7"),
    ];
    assert_eq!(rows, want.map(|(e, f, d)| (e, f.to_owned(), d.to_owned())));
}

#[test]
fn ap_data_91_the_gdf_trait_answers_from_the_library() {
    use ap_gdf::techset::TechsetdefLibrary as Gdf;
    let lib = library();
    let gdf: &dyn Gdf = &lib;
    assert_eq!(gdf.material_categories().unwrap(), ["Decal", "Geometry"]);
    assert_eq!(gdf.material_types_in("Geometry").unwrap(), ["lit_test", "unlit_test"]);
    assert!(gdf.is_material_type("unlit_test").unwrap());
    assert_eq!(gdf.tweaks_of("decal_test").unwrap().len(), 3);
    assert_eq!(gdf.tweak_union().unwrap().len(), lib.tweak_union().unwrap().len());
    // No `lit` in Geometry: a new material starts as Geometry's first type.
    assert_eq!(ap_gdf::techset::new_material_type(Some(gdf)).as_deref(), Some("lit_test"));
    let layout: Vec<String> = ap_gdf::techset::union_layout(gdf).unwrap().into_iter().map(|(f, _)| f).collect();
    assert_eq!(layout[0], "colorMap");
}

#[test]
fn ap_data_88_techsets_are_cached_per_name_and_type() {
    let lib = library();
    let a = lib.load("lit_test", MaterialType::Model).unwrap();
    let b = lib.load(" LIT_TEST ", MaterialType::Model).unwrap();
    assert!(std::sync::Arc::ptr_eq(&a, &b));
    assert!(!std::sync::Arc::ptr_eq(&a, &lib.load("lit_test", MaterialType::None).unwrap()));
    assert_eq!(a.name, "lit_test");
}
