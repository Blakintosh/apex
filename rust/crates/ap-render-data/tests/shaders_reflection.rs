//! Shader keys, deps files and DXBC reflection over synthetic data (AP-DATA-49, AP-DATA-85, AP-DATA-87, AP-RND-30,
//! AP-RND-39's constant reads).

#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used, reason = "a test fails by panicking")]


mod techsets_support;

use ap_render_data::shaders::{
    CacheHash, DxbcReflection, Md4, ShaderDefine, ShaderDependency, ShaderDepsFile, ShaderInputType, ShaderStage,
    ShaderVariableType, ShaderVariantKey, chain, define_key, extract_dxbc, reads_constant, seeded,
};
use techsets_support::dxbc::{Cb, Container, cb_read, cb_read_relative, var};

fn md4(data: &[u8]) -> String {
    let mut m = Md4::new();
    m.append(data);
    m.finish().to_digest_hex()
}

#[test]
fn ap_data_49_md4_is_rfc_1320() {
    assert_eq!(md4(b""), "31d6cfe0d16ae931b73c59d7e0c089c0");
    assert_eq!(md4(b"abc"), "a448017aaf21d8525fc10ae87aa6729d");
    assert_eq!(md4(b"message digest"), "d9130a8164549fe818874806e1c7014b");
    let long = b"12345678901234567890123456789012345678901234567890123456789012345678901234567890";
    assert_eq!(md4(long), "e33b4ddc9c38f2199c3e7b164fcc0536");
    // Fed in pieces, the same digest.
    let mut m = Md4::new();
    for chunk in long.chunks(7) {
        m.append(chunk);
    }
    assert_eq!(m.finish().to_digest_hex(), "e33b4ddc9c38f2199c3e7b164fcc0536");
    // Seeded = MD4(u32 0 || data); chain = MD4(previous || data).
    let mut seeded_input = vec![0u8; 4];
    seeded_input.extend_from_slice(b"abc");
    assert_eq!(seeded(b"abc").to_digest_hex(), md4(&seeded_input));
    let mut chained = seeded(b"abc").0.to_vec();
    chained.extend_from_slice(b"x");
    assert_eq!(chain(seeded(b"abc"), b"x").to_digest_hex(), md4(&chained));
}

#[test]
fn ap_data_49_define_keys_match_apes() {
    assert_eq!(define_key(&[]), CacheHash::ZERO);
    // Recorded from the C# (and APE's cache): every ToolsGfx techset stage starts with TOOLSGFX 1.
    assert_eq!(define_key(&[ShaderDefine::new("TOOLSGFX", "1")]).to_file_name(), "0c435377eeded282b002052b2c14e124");
    let a = define_key(&ShaderDefine::parse_list(["A 1", "B 2"]));
    let b = define_key(&ShaderDefine::parse_list(["B 2", "A 1"]));
    assert_ne!(a, b, "order is part of the key");
}

#[test]
fn ap_data_85_hash_file_names_print_little_endian_words() {
    let h = CacheHash([0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x10]);
    assert_eq!(h.to_file_name(), "04030201080706050c0b0a09100f0e0d");
    assert_eq!(h.to_digest_hex(), "0102030405060708090a0b0c0d0e0f10");
    assert_eq!(CacheHash::parse_file_name(&h.to_file_name()), Some(h));
    assert_eq!(CacheHash::parse_file_name("xyz"), None);
    assert_eq!(h.word0(), 0x0403_0201);
}

#[test]
fn ap_data_85_defines_and_keys() {
    assert_eq!(ShaderDefine::parse("  USE_OIT  "), ShaderDefine::new("USE_OIT", "1"));
    assert_eq!(ShaderDefine::parse("NAME\t  some value "), ShaderDefine::new("NAME", "some value"));
    assert_eq!(ShaderDefine::parse_list(["A", " ", "", "B 0"]).len(), 2);
    let mut key = ShaderVariantKey::new("ToolsGfx\\Deferred_Lighting.HLSL", ShaderStage::Vertex, ShaderDefine::parse_list(["X 1"]));
    assert_eq!(key.cache_folder(), "deferred_lighting.hlsl");
    assert_eq!((key.entry_point(), key.profile()), ("vs_main", "vs_5_0"));
    key.entry = Some("ls_main".into());
    assert_eq!(key.to_string(), "deferred_lighting.hlsl:ls_main/vs_5_0 [X=1]");
    let stages: Vec<(&str, &str)> = ShaderStage::ALL.iter().map(|s| (s.key(), s.target())).collect();
    assert_eq!(stages, [("vs", "vs_5_0"), ("gs", "gs_5_0"), ("hs", "hs_5_0"), ("ds", "ds_5_0"), ("ps", "ps_5_0"), ("cs", "cs_5_0")]);
}

#[test]
fn ap_data_85_deps_files_round_trip_and_reject_bad_layouts() {
    let deps = ShaderDepsFile {
        root: ShaderDependency { path: "test\\solid.hlsl".into(), signature: CacheHash([1; 16]) },
        includes: vec![ShaderDependency { path: "toolsgfx\\globals.hlsl".into(), signature: CacheHash([2; 16]) }],
        code_hash: CacheHash([3; 16]),
    };
    let bytes = deps.serialize().unwrap();
    assert_eq!(bytes.len(), 272 + 4 + 272 + 16);
    assert_eq!(ShaderDepsFile::parse(&bytes, "x").unwrap(), deps);
    let err = ShaderDepsFile::parse(&bytes[..bytes.len() - 1], "x").unwrap_err().to_string();
    assert!(err.starts_with("x: "), "{err}");
    let mut long = bytes.clone();
    long.push(0);
    assert!(ShaderDepsFile::parse(&long, "x").unwrap_err().to_string().contains("layout mismatch"));
    let mut huge = bytes;
    huge[272..276].copy_from_slice(&1000u32.to_le_bytes());
    assert!(ShaderDepsFile::parse(&huge, "x").unwrap_err().to_string().contains("exceeds the remaining"));
    let too_long = ShaderDepsFile { root: ShaderDependency { path: "a".repeat(256), signature: CacheHash::ZERO }, ..deps };
    assert!(too_long.serialize().is_err());
}

#[test]
fn ap_data_85_blob_payloads_hold_one_container() {
    assert!(extract_dxbc(&[0; 64], "b").unwrap_err().to_string().contains("No DXBC container in b."));
    let code = Container { major: 5, ..Container::default() }.build();
    let mut payload = (code.len() as u32).to_le_bytes().to_vec();
    payload.extend_from_slice(&code);
    assert_eq!(extract_dxbc(&payload, "b").unwrap(), code);
    payload[4 + 24..4 + 28].copy_from_slice(&100_000u32.to_le_bytes());
    assert!(extract_dxbc(&payload, "b").unwrap_err().to_string().contains("out of range"));
}

fn material_shader() -> Container {
    Container {
        major: 5,
        program_type: 0xFFFF,
        binds: vec![
            ("colorSampler", 3, 0),
            ("colorMap", 2, 0),
            ("CodeSceneConstBuffer", 0, 9),
            ("$Globals", 0, 0),
        ],
        cbs: vec![
            Cb {
                name: "$Globals",
                size: 48,
                kind: 0,
                vars: vec![var("colorTint", 0, 16, true, 3, 1, 4), var("unused", 16, 4, false, 3, 1, 1), var("flag", 32, 4, true, 1, 1, 1)],
            },
            Cb { name: "CodeSceneConstBuffer", size: 256, kind: 0, vars: vec![var("gScene", 0, 256, true, 3, 1, 4)] },
        ],
        inputs: vec![("SV_POSITION", 0, 0, 15), ("TEXCOORD", 0, 1, 3)],
        outputs: vec![("SV_TARGET", 0, 0, 15)],
        ..Container::default()
    }
}

#[test]
fn ap_rnd_30_ap_data_87_reflection_reads_bindings_layouts_and_signatures() {
    let r = DxbcReflection::parse(&material_shader().build()).unwrap();
    assert_eq!((r.major_version, r.minor_version, r.program_type), (5, 0, 0xFFFF));
    let names: Vec<&str> = r.bindings.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["colorSampler", "colorMap", "CodeSceneConstBuffer", "$Globals"]);
    let tex = r.find_binding("colorMap").unwrap();
    assert_eq!((tex.kind, tex.dimension, tex.bind_point, tex.bind_count), (ShaderInputType::Texture, 4, 0, 1));
    assert!(tex.kind.is_srv() && !ShaderInputType::Sampler.is_srv());
    let g = r.find_constant_buffer("$Globals").unwrap();
    assert_eq!(g.size, 48);
    let tint = g.find("colorTint").unwrap();
    assert_eq!((tint.start_offset, tint.size, tint.is_used, tint.kind, tint.columns), (0, 16, true, ShaderVariableType::Float, 4));
    assert!(!g.find("unused").unwrap().is_used);
    assert_eq!(g.find("flag").unwrap().kind, ShaderVariableType::Bool);
    let inputs: Vec<(&str, i32, u8)> = r.inputs.iter().map(|s| (s.semantic_name.as_str(), s.register, s.mask)).collect();
    assert_eq!(inputs, [("SV_POSITION", 0, 15), ("TEXCOORD", 1, 3)]);
    assert_eq!(r.outputs[0].semantic_name, "SV_TARGET");
    assert_eq!(ShaderInputType::from_raw(42), ShaderInputType::Other(42));
    assert_eq!(ShaderInputType::Other(42).raw(), 42);
    assert_eq!(ShaderInputType::UavRwStructuredWithCounter.raw(), 11);
}

#[test]
fn ap_data_87_a_container_without_rdef_or_a_malformed_one_is_an_error_not_a_panic() {
    assert_eq!(DxbcReflection::parse(b"nope").unwrap_err().0, "Not a DXBC container.");
    let no_rdef = Container { no_rdef: true, ..Container::default() }.build();
    assert_eq!(DxbcReflection::parse(&no_rdef).unwrap_err().0, "DXBC container has no RDEF chunk.");
    let good = material_shader().build();
    // Every truncation of a good container fails cleanly.
    for len in (0..good.len()).step_by(7) {
        let mut cut = good[..len].to_vec();
        if cut.len() >= 28 {
            cut[24..28].copy_from_slice(&(len as u32).to_le_bytes());
        }
        let _ = DxbcReflection::parse(&cut);
    }
    // A corrupt offset inside RDEF.
    let mut bad = good;
    let rdef_at = u32::from_le_bytes([bad[32], bad[33], bad[34], bad[35]]) as usize + 8;
    bad[rdef_at + 4..rdef_at + 8].copy_from_slice(&0x7fff_0000u32.to_le_bytes());
    assert!(DxbcReflection::parse(&bad).is_err());
}

#[test]
fn ap_rnd_39_constant_reads_find_immediate_reads_of_one_component() {
    let mut shader = material_shader();
    // cb9[3].y (the scene's time) read directly, cb9[5].x read through a relative index.
    shader.program = [cb_read(9, 3, 1), cb_read_relative(9, 5, 0)].concat();
    let code = shader.build();
    assert!(reads_constant(&code, 9, 3, 1));
    assert!(!reads_constant(&code, 9, 3, 0), "another component");
    assert!(!reads_constant(&code, 9, 4, 1), "another vec4");
    assert!(!reads_constant(&code, 0, 3, 1), "another register");
    assert!(!reads_constant(&code, 9, 5, 0), "an array read through a register is not a scalar read");
    assert!(!reads_constant(b"DXBC", 9, 3, 1), "no program chunk");
}

/// A stream-out geometry shader's outputs are an OSG5 chunk, whose elements lead with a stream index. The C# read
/// them with OSGN's layout: every name and register shifted (garbage outputs for 21 of BO3's cached geometry shaders,
/// and a throw for 7, which failed their `wireframe` technique). The port reads the stream first.
#[test]
fn ap_rnd_fix_osg5_signatures() {
    let gs = Container {
        major: 5,
        program_type: 0x4753,
        osg5: true,
        inputs: vec![("SV_POSITION", 0, 0, 15)],
        outputs: vec![("SV_POSITION", 0, 0, 15), ("COLOR", 0, 1, 15), ("TEXCOORD", 2, 2, 3)],
        ..Container::default()
    };
    let r = DxbcReflection::parse(&gs.build()).unwrap();
    let outputs: Vec<(u32, &str, i32, i32, u8)> =
        r.outputs.iter().map(|o| (o.stream, o.semantic_name.as_str(), o.semantic_index, o.register, o.mask)).collect();
    assert_eq!(outputs, [(0, "SV_POSITION", 0, 0, 15), (0, "COLOR", 0, 1, 15), (0, "TEXCOORD", 2, 2, 3)]);
    assert_eq!(r.inputs[0].stream, 0);
}
