//! Evaluating a material against its techset and binding it to shader variants (AP-DATA-92, AP-DATA-94,
//! AP-DATA-96, AP-RND-22's data half), over synthetic techsetdefs and DXBC.

#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used, reason = "a test fails by panicking")]


mod techsets_support;

use std::collections::HashMap;

use ap_render_data::shaders::{ShaderCache, ShaderCachePaths, ShaderCachePolicy, ShaderStage, ShaderVariantKey};
use ap_render_data::techsets::{
    EvaluatedTexture, ImageClass, MaterialType, TechsetdefLibrary, TextureAddressMode, TextureFilter, TextureMetrics,
    bind_stage, bind_technique, evaluate_material, filter_bits, sampler_from_bits, tile_bits,
};
use techsets_support::dxbc::{Cb, Container, var};
use techsets_support::{fixtures, scratch, write_ape_shader};

fn fields(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
}

fn library() -> TechsetdefLibrary {
    TechsetdefLibrary::new(&fixtures().join("techsets")).unwrap()
}

fn tree(name: &str, text: &str) -> TechsetdefLibrary {
    let root = scratch(name);
    std::fs::create_dir_all(root.join("types")).unwrap();
    std::fs::write(root.join("types").join("t.techsetdef"), text).unwrap();
    TechsetdefLibrary::new(&root).unwrap()
}

#[test]
fn ap_data_92_gdt_values_defaults_colours_and_axes() {
    let lib = library();
    let t = lib.load("lit_test", MaterialType::None).unwrap();
    let m = evaluate_material(
        &t,
        &fields(&[
            ("colorMap", "  "),
            ("NORMALMAP", "bricks_n"),
            ("colorTint", "0.5 0.25"),
            ("glossRangeMin", "0.2"),
            ("glossRangeMax", "0.8"),
            ("tileColor", "tile both*"),
            ("filterColor", "aniso2x (mip linear)"),
        ]),
        None,
    );
    let color = &m.textures["colorMap"];
    assert_eq!((color.image_name.as_str(), color.is_default, color.is_builtin()), ("$white_diffuse", true, true), "an empty value takes the default");
    let normal = &m.textures["normalMap"];
    assert_eq!((normal.image_name.as_str(), normal.is_default, normal.class), ("bricks_n", false, ImageClass::Normal), "a field found ignoring case");
    let tint = &m.constants["colorTint"];
    assert_eq!(tint.expression, "float4( 0.5, 0.25, 0, 0 )", "a colour's missing parts are 0");
    assert_eq!(tint.values, [0.5, 0.25, 0.0, 0.0]);
    assert_eq!(m.constants["glossRange"].expression, "float2( 0.2, (0.8 * 2) )");
    assert_eq!(m.constants["glossRange"].values, [0.2, 1.6]);
    assert_eq!(m.constants["detailScale"].values, [0.5]);
    let detail = &m.constants["detail"];
    assert_eq!(detail.expression, "float4( 0.5, 2.5, (srgb_to_linear( 0.5 )), 0 )", "an axis naming a float1 inlines its x");
    assert!((detail.values[2] - 0.214_041_140_482_232_55).abs() < 1e-15);
    let s = &m.samplers["colorSampler"];
    assert_eq!((s.tile.as_str(), s.filter.as_str(), s.state_bits), ("tile both*", "aniso2x (mip linear)", 19));
    assert_eq!((s.description.filter, s.description.max_anisotropy), (TextureFilter::Anisotropic, 2));
    let e = &m.samplers["emissiveSampler"];
    assert_eq!(e.state_bits, 0x2A0 | 2, "an inline sampler's positional strings");
    assert_eq!((e.description.address_u, e.description.address_v, e.description.max_lod), (TextureAddressMode::Clamp, TextureAddressMode::Clamp, 0.0));
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);

    let defaults = evaluate_material(&t, &fields(&[]), None);
    assert_eq!(defaults.constants["colorTint"].values, [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(
        defaults.warnings,
        [
            "colorSampler: GDT field 'tileColor' is missing (no default)",
            "colorSampler: GDT field 'filterColor' is missing (no default)",
            "colorSampler: unknown tile '', using 'tile both'",
            "colorSampler: unknown filter '', using 'linear (mip linear)'"
        ]
    );
    assert_eq!(defaults.samplers["colorSampler"].state_bits, 18);
}

#[test]
fn ap_data_92_recursion_errors_broadcasts_and_texture_metrics() {
    let lib = tree(
        "data92-eval",
        r#"
Texture( "colorMap" ) { image = Image( <colorMap, $black> ) semantic = "hdr", "colorMap", "bogus" }
Texture( "literal" ) { image = "$identitynormalmap" }
Color( "grey" ) { value = "0.5" }
Bool( "flag" ) { value = <useIt> }
Int( "count" ) { value = "<count, 2> + 0.4" }
uint2( "dims" ) { x = "colorMap.width" y = <height> }
float1( "a" ) { value = "b + 1" }
float1( "b" ) { value = "a + 1" }
float1( "bad" ) { value = "1 +" }
float3( "swz" ) { value = "float4( 1, 2, 3, 4 ).zyx * grey.x" }
"#,
    );
    let t = lib.load("t", MaterialType::None).unwrap();
    struct Metrics;
    impl TextureMetrics for Metrics {
        fn property(&self, texture: &EvaluatedTexture, property: &str) -> Option<f64> {
            (texture.name == "colorMap" && property == "width").then_some(256.0)
        }
    }
    let m = evaluate_material(&t, &fields(&[("useIt", "1"), ("height", "64")]), Some(&Metrics));
    assert_eq!(m.textures["colorMap"].class, ImageClass::HdrColor, "the first semantic picks the class");
    assert_eq!(m.textures["colorMap"].allowed_classes, [ImageClass::HdrColor, ImageClass::Color]);
    assert_eq!((m.textures["literal"].image_name.as_str(), m.textures["literal"].class), ("$identitynormalmap", ImageClass::Color));
    assert_eq!(m.constants["grey"].values, [0.5; 4], "a Color with a scalar value is broadcast");
    assert_eq!(m.constants["flag"].values, [1.0]);
    assert_eq!(m.constants["count"].as_int(), 2);
    assert_eq!(m.constants["dims"].values, [256.0, 64.0], "a texture property from the image metrics");
    assert_eq!(m.constants["swz"].values, [1.5, 1.0, 0.5]);
    assert_eq!(m.constants["bad"].values, [0.0]);
    // a evaluates b, which finds a mid-evaluation: b's expression fails (0) and a is 0 + 1.
    assert_eq!((m.constants["a"].values[0], m.constants["b"].values[0]), (1.0, 0.0));
    assert_eq!(
        m.warnings,
        [
            "a: recursive constant reference",
            "b: Expression \"a + 1\": unknown name 'a'; using 0",
            "bad: Expression \"1 +\": unexpected end; using 0"
        ]
    );
    let without = evaluate_material(&t, &fields(&[]), None);
    assert!(without.warnings.iter().any(|w| w == "dims: Expression \"float2( (colorMap.width), 0 )\": unknown name 'colorMap'; using 0"));
    assert!(without.warnings.iter().any(|w| w == "flag: GDT field 'useIt' is missing (no default)"));
}

#[test]
fn ap_data_94_sampler_strings_to_states() {
    assert_eq!(tile_bits("  Mirror Both*  "), Some(0x1E0));
    assert_eq!(tile_bits("no tile"), Some(0x2A0));
    assert_eq!(tile_bits("sideways"), None);
    assert_eq!(filter_bits("mip standard (2x bilinear)"), Some(11));
    assert_eq!(filter_bits("ANISO16X (MIP LINEAR)"), Some(22));
    assert_eq!(filter_bits("blurry"), None);
    let d = sampler_from_bits(0x080 | 22, 0.0);
    assert_eq!((d.filter, d.max_anisotropy), (TextureFilter::Anisotropic, 16));
    assert_eq!((d.address_u, d.address_v, d.address_w), (TextureAddressMode::Wrap, TextureAddressMode::Clamp, TextureAddressMode::Wrap));
    assert_eq!(d.max_lod, f32::MAX);
    let d = sampler_from_bits(10, 0.0);
    assert_eq!((d.filter, d.max_lod), (TextureFilter::MinMagLinearMipPoint, f32::MAX));
    let d = sampler_from_bits(1 | 0x800, 0.25);
    assert_eq!((d.filter, d.max_lod, d.border_color, d.mip_lod_bias), (TextureFilter::MinMagMipPoint, 0.0, [1.0; 4], 0.25));
    assert_eq!(sampler_from_bits(7 | 0x10, 0.0).filter, TextureFilter::ComparisonMinMagMipLinear);
}

fn material_dxbc(globals_at: u32, extra: Vec<(&'static str, u32, u32)>) -> Vec<u8> {
    let mut binds = vec![
        ("colorSampler", 3, 0),
        ("colorMap", 2, 0),
        ("normalMap", 2, 1),
        ("codeShadow", 2, 54),
        ("codeSampler", 3, 12),
        ("CodeSceneConstBuffer", 0, 9),
        ("$Globals", 0, globals_at),
    ];
    binds.extend(extra);
    Container {
        major: 5,
        program_type: 0xFFFF,
        binds,
        cbs: vec![
            Cb {
                name: "$Globals",
                size: 48,
                kind: 0,
                vars: vec![
                    var("colorTint", 0, 16, true, 3, 1, 4),
                    var("detailScale", 16, 4, false, 3, 1, 1),
                    var("flag", 20, 4, true, 1, 1, 1),
                    var("count", 24, 4, true, 2, 1, 1),
                    var("glossRange", 32, 8, true, 3, 1, 2),
                ],
            },
            Cb { name: "CodeSceneConstBuffer", size: 64, kind: 0, vars: vec![var("gScene", 0, 64, true, 3, 1, 4)] },
        ],
        ..Container::default()
    }
    .build()
}

fn cache_with(name: &str, entries: &[(ShaderVariantKey, Vec<u8>)]) -> ShaderCache {
    let root = scratch(name);
    let paths = ShaderCachePaths::for_install(&root, &root.join("apex"));
    for (key, dxbc) in entries {
        write_ape_shader(&paths.ape, key, dxbc);
    }
    ShaderCache::new(paths, ShaderCachePolicy::from_setting("ape-only"), None)
}

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

#[test]
fn ap_rnd_22_ap_data_96_a_stage_binds_globals_textures_and_samplers_by_name() {
    let lib = tree(
        "data96-bind",
        r#"
Texture( "colorMap" ) { image = Image( <colorMap, $white_diffuse> ) }
Texture( "normalMap" ) { image = Image( <normalMap, $identitynormalmap> ) semantic = "normalMap" }
Sampler( "colorSampler", "tile both", "linear (mip linear)" ) {}
Color( "colorTint" ) { value = "float4( 0.5, 0.5, 0.5, 1 )" }
Bool( "flag" ) { value = "2" }
Int( "count" ) { value = "2.5" }
float2( "glossRange" ) { x = "0.25" y = "0.75" }
Technique( "lit" ) { source = "t.hlsl" vs = VertexShader() {} ps = PixelShader() {} }
"#,
    );
    let t = lib.load("t", MaterialType::None).unwrap();
    let lit = t.technique("lit").unwrap();
    let ps = lit.stage(ShaderStage::Pixel).unwrap();
    let vs = lit.stage(ShaderStage::Vertex).unwrap();
    let vs_code = Container { major: 5, program_type: 0xFFFE, binds: vec![("CodeSceneConstBuffer", 0, 9)], ..Container::default() }.build();
    let cache = cache_with("data96-cache", &[(ps.variant_key(), material_dxbc(0, vec![])), (vs.variant_key(), vs_code)]);
    let m = evaluate_material(&t, &fields(&[("colorMap", "bricks")]), None);

    let bound = bind_technique(&cache, lit, &m).unwrap();
    assert_eq!(bound.len(), 2);
    assert!(bound[0].material_constants.is_none() && bound[0].textures.is_empty() && bound[0].errors.is_empty());
    let b = &bound[1];
    assert!(b.errors.is_empty(), "{:?}", b.errors);
    let tex: Vec<(i32, &str, &str)> = b.textures.iter().map(|x| (x.binding.bind_point, x.binding.name.as_str(), x.texture.image_name.as_str())).collect();
    assert_eq!(tex, [(0, "colorMap", "bricks"), (1, "normalMap", "$identitynormalmap")], "material SRVs below t18, in slot order");
    let smp: Vec<(i32, u32)> = b.samplers.iter().map(|x| (x.binding.bind_point, x.sampler.state_bits)).collect();
    assert_eq!(smp, [(0, 18)], "material samplers below s12");
    let cb = b.material_constants.as_deref().unwrap();
    assert_eq!(cb.len(), 48);
    let w = words(cb);
    assert_eq!(&w[..4], [0.5f32.to_bits(), 0.5f32.to_bits(), 0.5f32.to_bits(), 1.0f32.to_bits()]);
    assert_eq!(w[4], 0, "an unused variable stays zero");
    assert_eq!((w[5], w[6]), (1, 3), "BOOL is 0 or 1, INT is (int)(v + 0.5)");
    assert_eq!(&w[8..10], [0.25f32.to_bits(), 0.75f32.to_bits()], "rows x cols components");
    assert_eq!(&w[10..], [0, 0]);
}

#[test]
fn ap_data_96_what_apes_validation_rejects() {
    let lib = tree(
        "data96-errors",
        r#"
Texture( "colorMap" ) { image = Image( <colorMap, $white_diffuse> ) }
Color( "colorTint" ) { value = "1 1 1 1" }
Technique( "lit" ) { source = "t.hlsl" ps = PixelShader() {} }
"#,
    );
    let t = lib.load("t", MaterialType::None).unwrap();
    let ps = t.technique("lit").unwrap().stage(ShaderStage::Pixel).unwrap();
    let code = material_dxbc(1, vec![("gapMap", 2, 3), ("Other", 0, 2)]);
    let cache = cache_with("data96-errors-cache", &[(ps.variant_key(), code)]);
    let m = evaluate_material(&t, &fields(&[]), None);
    let b = bind_stage(cache.load(&ps.variant_key()).unwrap(), ps, &m).unwrap();
    assert_eq!(
        b.errors,
        [
            "ps: $Globals is at b1, expected b0",
            "ps: Can't find constant param name 'flag'",
            "ps: Can't find constant param name 'count'",
            "ps: Can't find constant param name 'glossRange'",
            "ps: no Sampler element named 'colorSampler'",
            "ps: no Texture element named 'normalMap'",
            "ps: texture 'gapMap' at t3 breaks contiguous material slots",
            "ps: no Texture element named 'gapMap'"
        ]
    );
}

#[test]
fn ap_data_96_an_unexpected_constant_buffer_is_named() {
    let lib = tree("data96-cb", "Technique( \"lit\" ) { source = \"t.hlsl\" ps = PixelShader() {} }\n");
    let t = lib.load("t", MaterialType::None).unwrap();
    let ps = t.technique("lit").unwrap().stage(ShaderStage::Pixel).unwrap();
    let code = Container {
        major: 5,
        binds: vec![("Custom", 0, 3), ("CodeObjectConstBuffer", 0, 10)],
        cbs: vec![
            Cb { name: "Custom", size: 16, kind: 0, vars: vec![] },
            Cb { name: "CodeObjectConstBuffer", size: 16, kind: 0, vars: vec![var("x", 0, 4, true, 3, 1, 1)] },
            Cb { name: "tex", size: 16, kind: 1, vars: vec![] },
        ],
        ..Container::default()
    }
    .build();
    let cache = cache_with("data96-cb-cache", &[(ps.variant_key(), code)]);
    let b = bind_stage(cache.load(&ps.variant_key()).unwrap(), ps, &evaluate_material(&t, &fields(&[]), None)).unwrap();
    assert_eq!(b.errors, ["ps: unexpected constant buffer 'Custom'"], "code buffers and tbuffers are not the material's");
    assert!(b.material_constants.is_none());
}
