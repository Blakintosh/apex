//! The asset layer: xmodel LOD slots, the xmesh/xanim/xbin parsers' guards, GPU packing limits, DXGI helpers, the image
//! cache and the built-in images, the stock cache, and the model cache locator (with a fake cache pipeline behind it).
//! Ported from Apex.Shots `AutoLodChecks` and the data layer's own contracts.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, reason = "a test fails by panicking")]

mod scene_support;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ap_render_data::assets::dxgi;
use ap_render_data::assets::gdt::GdtLookup;
use ap_render_data::assets::image_cache::{FileSigner, parse_file_name};
use ap_render_data::assets::model_locator::resolve_under;
use ap_render_data::assets::{
    BuiltinImages, CacheDirs, CacheMatch, CacheOrigin, CachePolicy, CachedImage, ConvertJob, Converted, GpuMesh, ImageCache, ImageClass,
    ImageSettings, KeyedFile, LocatorBackend, ModelCacheLocator, StockCache, StockManifestLookup, XAnimData, XBinCache, XMeshData,
    XModelLodSlots, XAnimQuery,
};
use scene_support::*;

fn fields(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

// ── LOD slots (Shots AutoLodChecks.AutoLodSlotChecks) ─────────────────────────────────────────────────────────────

#[test]
fn ap_data_66_lod_slots_three_auto_lods_follow_lod0() {
    let aac = fields(&[
        ("filename", r"world_war_2\\xmodels\\a\\a_lod0.xmodel_bin"),
        ("autogenMediumLod", "1"),
        ("autogenMediumLodPercent", "50"),
        ("mediumLod", ""),
        ("autogenLowLod", "1"),
        ("autogenLowLodPercent", "25"),
        ("autogenLowestLod", "1"),
        ("autogenLowestLodPercent", "12"),
        ("autogenLod4", "0"),
        ("autogenLod4Percent", "13"),
        ("lod4File", ""),
    ]);
    let s = XModelLodSlots::read(&aac);
    assert_eq!(s.len(), 4);
    assert!(s.iter().skip(1).all(|x| x.autogen && x.file == aac["filename"]));
    assert_eq!(s.iter().map(|x| x.percent).collect::<Vec<_>>(), vec![100, 50, 25, 12]);
    assert!(XModelLodSlots::has_autogen(&aac));
}

#[test]
fn ap_data_66_lod_slots_an_auto_lod_after_an_authored_one_decimates_that_file() {
    let mixed = fields(&[
        ("filename", "a_lod0.xmodel_bin"),
        ("mediumLod", "a_lod1.xmodel_bin"),
        ("autogenLowLod", "1"),
        ("autogenLowLodPercent", "40"),
        ("lowLod", "stale.xmodel_bin"),
        ("lowestLod", ""),
        ("lod4File", "a_lod4.xmodel_bin"),
    ]);
    let s = XModelLodSlots::read(&mixed);
    assert_eq!(s.len(), 3);
    assert!(s[2].autogen && s[2].file == "a_lod1.xmodel_bin" && s[2].percent == 40);
    // The list stops at the first slot with neither a file nor auto-generate.
    assert!(s.iter().all(|x| x.index < 3));
    assert!(!XModelLodSlots::has_autogen(&fields(&[("filename", "a")])));
}

#[test]
fn ap_data_66_lod_slots_auto_generate_needs_a_lod0() {
    assert!(XModelLodSlots::read(&fields(&[("autogenMediumLod", "1")])).is_empty());
}

#[test]
fn ap_data_66_lod_slots_a_percent_the_gdt_leaves_out_is_the_gdf_default() {
    let d = XModelLodSlots::read(&fields(&[
        ("filename", "a"),
        ("autogenMediumLod", "1"),
        ("autogenLowLod", "1"),
        ("autogenLowestLod", "1"),
        ("autogenLod4", "1"),
    ]));
    assert_eq!(d.iter().skip(1).map(|x| x.percent).collect::<Vec<_>>(), vec![50, 25, 13, 13]);
}

#[test]
fn ap_data_66_lod_slots_percents_are_clamped_and_rounded() {
    let one = |pct: &str| {
        XModelLodSlots::read(&fields(&[("filename", "a"), ("autogenMediumLod", "1"), ("autogenMediumLodPercent", pct)]))[1].percent
    };
    assert_eq!(one("140"), 100);
    assert_eq!(one("12.6"), 13);
    assert_eq!(one("-5"), 0);
    // Banker's rounding, as Math.Round.
    assert_eq!(one("12.5"), 12);
    assert_eq!(one("13.5"), 14);
    // Not a number: the default.
    assert_eq!(one("lots"), 50);
}

// ── the recoil blend (Shots RecoilChecks.RecoilBlendChecks) ───────────────────────────────────────────────────────

mod recoil {
    use super::*;
    use ap_render_data::animation::{AnimBlendClip, AnimClip, WorldSpaceClip, WorldSpaceFrame};
    use ap_render_data::assets::math::{Quat, Vec3};

    fn skeleton() -> Arc<ap_render_data::animation::AnimSkeleton> {
        Arc::new(simple_skeleton(
            &["tag_view", "tag_torso", "j_arm"],
            &[("tag_torso", -1, Vec3::ZERO), ("j_arm", 0, Vec3::new(1.0, 0.0, 0.0))],
            &[Vec3::ZERO, Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0)],
        ))
    }

    fn clip(parts: &[&str], frames: &[&[Vec3]]) -> Arc<WorldSpaceClip> {
        let frames = frames
            .iter()
            .map(|f| WorldSpaceFrame { rotations: f.iter().map(|_| Quat::IDENTITY).collect(), positions: f.to_vec() })
            .collect();
        Arc::new(WorldSpaceClip::new(parts.iter().map(|s| s.to_string()).collect(), 30.0, frames, no_notes()))
    }

    fn near(a: Vec3, b: Vec3) -> bool {
        a.distance(b) < 1e-4
    }

    #[test]
    fn ap_prev_recoil_blend_hip_ads_and_halfway() {
        let sk = skeleton();
        let idle = clip(&["tag_torso", "j_arm"], &[&[Vec3::ZERO, Vec3::new(10.0, -5.0, -5.0)], &[Vec3::ZERO, Vec3::new(10.0, -5.0, -5.0)]]);
        let ads_up = clip(&["tag_torso"], &[&[Vec3::ZERO], &[Vec3::new(-8.0, 4.0, 0.0)]]);
        let blend = Arc::new(AnimBlendClip::new(idle.clone(), ads_up, 1.0));
        let mut mixed = (Arc::clone(&blend) as Arc<dyn AnimClip>).bind(Arc::clone(&sk));
        let mut alone = (idle as Arc<dyn AnimClip>).bind(Arc::clone(&sk));
        alone.evaluate_world(0.0);
        mixed.evaluate_world(0.0);
        // At hip the pose is the idle anim's, bit for bit.
        assert!(mixed.world().iter().zip(alone.world()).all(|(a, b)| a.quat == b.quat && a.trans == b.trans));

        // At ADS a bone the ADS-up anim keys takes its last frame, and the arms keep their idle pose on it.
        blend.set_weight(1.0);
        mixed.evaluate_world(0.0);
        assert!(near(mixed.world()[0].trans, Vec3::new(-8.0, 4.0, 0.0)), "{:?}", mixed.world()[0].trans);
        assert!(near(mixed.world()[1].trans, Vec3::new(2.0, -1.0, -5.0)), "{:?}", mixed.world()[1].trans);

        // Halfway is halfway.
        blend.set_weight(0.5);
        mixed.evaluate_world(0.0);
        assert!(near(mixed.world()[1].trans, Vec3::new(6.0, -3.0, -5.0)), "{:?}", mixed.world()[1].trans);
    }

    #[test]
    fn ap_prev_recoil_blend_an_ads_anim_that_keys_every_bone_is_that_anim_at_ads() {
        let sk = skeleton();
        let idle = clip(&["tag_torso", "j_arm"], &[&[Vec3::ZERO, Vec3::new(10.0, -5.0, -5.0)], &[Vec3::ZERO, Vec3::new(10.0, -5.0, -5.0)]]);
        let full = clip(&["tag_torso", "j_arm"], &[&[Vec3::new(1.0, 2.0, 3.0), Vec3::new(4.0, 5.0, 6.0)]]);
        let whole = Arc::new(AnimBlendClip::new(idle, full, 0.0));
        whole.set_weight(1.0);
        let mut pose = (whole as Arc<dyn AnimClip>).bind(sk);
        pose.evaluate_world(0.0);
        assert!(near(pose.world()[0].trans, Vec3::new(1.0, 2.0, 3.0)));
        assert!(near(pose.world()[1].trans, Vec3::new(4.0, 5.0, 6.0)));
    }
}

// ── fixes found while porting ─────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_prev_fix_frame_pair_negative_time() {
    use ap_render_data::animation::frame_pair;
    // 0.4.4 gave a lerp-to of -48 for 100 frames at t = -0.5 and indexed an array with it.
    let (frame, lerp_to, _) = frame_pair(100, -0.5);
    assert_eq!((frame, lerp_to), (0, 0));
    // In range it is APE's pair: f = (N-1)t, the next frame, the fraction.
    let (frame, lerp_to, frac) = frame_pair(12, 0.5);
    assert_eq!((frame, lerp_to), (5, 6));
    assert_eq!(frac, 0.5);
    // The last frame lerps to itself; a time past the end clamps to it.
    assert_eq!(frame_pair(12, 1.0).0, 11);
    assert_eq!(frame_pair(12, 1.0).1, 11);
    assert_eq!(frame_pair(12, 1.7).1, 11);
    // A single frame is frame 0.
    assert_eq!(frame_pair(1, 0.7), (0, 0, 0.0));
}

#[test]
fn ap_prev_fix_exposure_with_inverted_ev_range() {
    use ap_render_data::lighting::SunParameters;
    // 0.4.4 threw (Math.Clamp) when an SSI's evmin was above its evmax.
    let sun = SunParameters::from_gdt("inverted", &fields(&[("evmin", "5"), ("evmax", "-5")]));
    let e = sun.exposure_for(1.0);
    assert!(e.is_finite() && e > 0.0);
    // evmax wins: 2^(-5 - 3).
    assert_eq!(e, 2f32.powi(-8));
    // A sane range clamps both ways: log2(1) + 5 = 5 is above evmax 3, so 2^(3 - 3).
    let sun = SunParameters::from_gdt("clamped", &fields(&[("evmin", "-1"), ("evmax", "3")]));
    assert_eq!(sun.exposure_for(1.0), 1.0);
    assert_eq!(sun.exposure_for(1.0 / 4096.0), 2f32.powi(-4));
}

// ── DXGI ──────────────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_data_dxgi_formats_classify_like_the_cache_needs() {
    for f in [dxgi::BC1_UNORM, dxgi::BC2_UNORM, dxgi::BC3_UNORM_SRGB, dxgi::BC4_UNORM, dxgi::BC5_UNORM, dxgi::BC6H_UF16, dxgi::BC7_UNORM] {
        assert!(dxgi::is_block_compressed(f), "{f}");
    }
    for f in [dxgi::R8_UNORM, dxgi::R8G8B8A8_UNORM, dxgi::R16G16B16A16_FLOAT, 0, 69, 85, 93] {
        assert!(!dxgi::is_block_compressed(f), "{f}");
    }
    assert_eq!((dxgi::block_bytes(dxgi::BC1_UNORM), dxgi::block_bytes(dxgi::BC4_UNORM), dxgi::block_bytes(dxgi::BC7_UNORM)), (8, 8, 16));
    assert_eq!(dxgi::block_bytes(dxgi::R8_UNORM), 0);
    assert!(dxgi::is_srgb(dxgi::BC7_UNORM_SRGB) && !dxgi::is_srgb(dxgi::BC7_UNORM));
    assert_eq!(dxgi::to_linear(dxgi::BC7_UNORM_SRGB), dxgi::BC7_UNORM);
    assert_eq!(dxgi::to_srgb(dxgi::R8G8B8A8_UNORM), dxgi::R8G8B8A8_UNORM_SRGB);
    assert_eq!(dxgi::to_srgb(dxgi::BC5_UNORM), dxgi::BC5_UNORM);
    assert_eq!(dxgi::name(dxgi::BC6H_UF16), "BC6H_UF16");
    assert_eq!(dxgi::name(1234), "DXGI_1234");
}

// ── parser guards ─────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_data_64_xmesh_parse_refuses_what_does_not_fit() {
    let good = fixture("rig.xmesh");
    assert!(XMeshData::parse(&good, "rig").is_ok());
    // Trailing bytes: a layout mismatch.
    let mut extra = good.clone();
    extra.push(0);
    assert!(XMeshData::parse(&extra, "rig").unwrap_err().to_string().contains("layout mismatch"));
    // Truncated anywhere: an error, never a panic.
    for cut in [0, 3, 100, 800, good.len() / 2, good.len() - 1] {
        assert!(XMeshData::parse(&good[..cut], "rig").is_err(), "cut at {cut}");
    }
    // A bone count larger than the file.
    let mut huge = good.clone();
    huge[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(XMeshData::parse(&huge, "rig").unwrap_err().to_string().contains("exceeds the remaining"));
}

#[test]
fn ap_data_72_xanim_and_xbin_67_parse_refuse_what_does_not_fit() {
    let good = fixture("walk.xanim");
    assert!(XAnimData::parse(&good, "walk").is_ok());
    for cut in [0, 7, 40, good.len() / 2, good.len() - 1] {
        assert!(XAnimData::parse(&good[..cut], "walk").is_err(), "cut at {cut}");
    }
    let mut extra = good;
    extra.push(1);
    assert!(XAnimData::parse(&extra, "walk").is_err());

    let mut xbin = 2u32.to_le_bytes().to_vec();
    for name in ["mtl_one", "mtl_two"] {
        let mut b = [0u8; 128];
        b[..name.len()].copy_from_slice(name.as_bytes());
        xbin.extend_from_slice(&b);
    }
    assert_eq!(XBinCache::parse(&xbin, "xbin").unwrap(), vec!["mtl_one", "mtl_two"]);
    xbin.push(0);
    assert!(XBinCache::parse(&xbin, "xbin").is_err());
}

#[test]
fn ap_data_68_gpu_mesh_refuses_a_surface_with_too_many_vertices_for_16_bit_indices() {
    let mut mesh = XMeshData::parse(&fixture("rig.xmesh"), "rig").unwrap();
    let v = mesh.surfaces[0].vertices[0];
    mesh.surfaces[0].vertices = vec![v; 65535];
    let err = GpuMesh::from_xmesh(&mesh).unwrap_err().to_string();
    assert!(err.contains("65535 vertices"), "{err}");
    mesh.surfaces[0].vertices.truncate(65534);
    assert!(GpuMesh::from_xmesh(&mesh).is_ok());
}

#[test]
fn ap_data_68_gpu_mesh_vertex_bytes_are_44_bytes_and_index_lists_are_seven() {
    let gpu = GpuMesh::from_xmesh(&XMeshData::parse(&fixture("rig.xmesh"), "rig").unwrap()).unwrap();
    for s in &gpu.surfaces {
        assert_eq!(s.vertex_bytes().len(), s.vertices.len() * 44);
        assert_eq!(s.indices.len(), s.triangle_count * 3 * 7);
        assert_eq!(s.index_bytes().len(), s.indices.len() * 2);
        // List 4 (the first reversed list) is the reverse of list 3's triangles.
        let per = s.indices_per_list();
        let fwd = &s.indices[s.list_start(1)..s.list_start(1) + per];
        let rev = &s.indices[s.list_start(2)..s.list_start(2) + per];
        let tri = |l: &[u16], i: usize| [l[i * 3], l[i * 3 + 1], l[i * 3 + 2]];
        assert_eq!(tri(fwd, 0), tri(rev, s.triangle_count - 1));
    }
    assert!(gpu.has_bones());
}

#[test]
fn ap_data_vertex_declaration_follows_the_shaders_inputs() {
    use ap_render_data::assets::gpu_mesh::{GenericVertexLayout, VertexInput};
    let input = |n: &str, i: u32, sv: u32| VertexInput { semantic_name: n.to_string(), semantic_index: i, system_value: sv };
    let els = GenericVertexLayout::for_shader(&[input("TEXCOORD", 0, 0), input("POSITION", 0, 0), input("SV_VertexID", 0, 6), input("INSTANCEID", 0, 0), input("normal", 0, 0)])
        .unwrap();
    let names: Vec<_> = els.iter().map(|e| e.semantic_name).collect();
    assert_eq!(names, vec!["POSITION", "TEXCOORD", "NORMAL", "INSTANCEID"]);
    let err = GenericVertexLayout::for_shader(&[input("TEXCOORD", 3, 0)]).unwrap_err().to_string();
    assert!(err.contains("TEXCOORD3") && err.contains("generic"), "{err}");
}

// ── the image cache ───────────────────────────────────────────────────────────────────────────────────────────────

/// Signs a file by hashing its bytes (the real signer is the cache pipeline's).
struct ContentSigner;

fn sig_of(bytes: &[u8]) -> String {
    let (mut a, mut b) = (0xcbf29ce484222325u64, 0x84222325cbf29ce4u64);
    for &x in bytes {
        a = (a ^ u64::from(x)).wrapping_mul(0x100000001b3);
        b = (b.rotate_left(5) ^ u64::from(x)).wrapping_mul(0x9E3779B97F4A7C15);
    }
    format!("{a:016x}{b:016x}")
}

impl FileSigner for ContentSigner {
    fn file_signature(&self, path: &Path) -> Option<String> {
        std::fs::read(path).ok().map(|b| sig_of(&b))
    }
}

fn image_payload(format: u32, levels: &[(i32, i32, i32)]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&format.to_le_bytes());
    v.extend_from_slice(&2u32.to_le_bytes());
    v.extend_from_slice(&(levels.len() as u32).to_le_bytes());
    for &(w, h, bpp) in levels {
        for x in [w, h, bpp] {
            v.extend_from_slice(&(x as u32).to_le_bytes());
        }
        v.extend(std::iter::repeat_n(0xAB, ((i64::from(w) * i64::from(h) * i64::from(bpp)) >> 3) as usize));
    }
    v
}

struct Install {
    root: PathBuf,
    cache: ImageCache,
}

fn image_install(name: &str) -> Install {
    let root = temp_dir(name);
    let cache = ImageCache::new(root.join("images").join("v20"), root.join("texture_assets"), Vec::new(), Arc::new(ContentSigner));
    Install { root, cache }
}

fn put_image(install: &Install, settings: &str, source: &str, face: usize, hash: &str, payload: &[u8]) -> PathBuf {
    let path = install.root.join("images").join("v20").join(settings).join(format!("{source}_{face}_{hash}.lz4"));
    write_lz4_literal(&path, payload);
    path
}

#[test]
fn ap_data_73_image_cache_file_names_parse_the_way_apes_are_written() {
    let h = "0123456789abcdef0123456789ABCDEF";
    assert_eq!(parse_file_name(&format!("foo_c.png_0_{h}.lz4")), Some(("foo_c.png".to_string(), 0, h.to_ascii_lowercase())));
    assert_eq!(parse_file_name(&format!("sky_ft.exr_5_{h}.LZ4")).map(|x| x.1), Some(5));
    assert_eq!(parse_file_name(&format!("a_0_{h}.lz4")).map(|x| x.0), Some("a".to_string()));
    // Too short, wrong hash length, non-hex, not an lz4, no face digit.
    assert!(parse_file_name(&format!("_0_{h}.lz4")).is_none());
    assert!(parse_file_name(&format!("a_0_{}.lz4", &h[1..])).is_none());
    assert!(parse_file_name(&format!("a_0_{}g.lz4", &h[1..])).is_none());
    assert!(parse_file_name(&format!("a_0_{h}.bin")).is_none());
    assert!(parse_file_name(&format!("a_x_{h}.lz4")).is_none());
}

#[test]
fn ap_data_74_image_settings_name_the_cache_folder() {
    let mut s = ImageSettings::new(0, ImageClass::Color);
    assert_eq!(s.to_directory_name(), "Texture_color_mipAvg");
    s.compression = 5;
    s.mip_mode = 6;
    assert_eq!(s.to_directory_name(), "Texture_color_uncomp_mipNone");
    let mut n = ImageSettings::new(2, ImageClass::Normal);
    n.clamp_u = true;
    n.clamp_v = true;
    n.mip_base = 2;
    n.premultiplied_alpha = true;
    assert_eq!(n.to_directory_name(), "Cube_normal_clampUV_mipAvg_mipBase2_var100_premul");
    let mut c = ImageSettings::new(0, ImageClass::Color);
    c.compression = 3;
    c.clamp_v = true;
    assert_eq!(c.to_directory_name(), "Texture_color_lowColor_clampV_mipAvg");
    c.compression = 4;
    assert_eq!(c.to_directory_name(), "Texture_color_noAlpha_clampV_mipAvg");
    // low-color and no-alpha belong to the color class only.
    let mut sc = ImageSettings::new(0, ImageClass::Scalar);
    sc.compression = 3;
    assert_eq!(sc.to_directory_name(), "Texture_scalar_mipAvg");
}

#[test]
fn ap_data_73_image_payloads_parse_and_know_their_row_pitch() {
    let payload = image_payload(dxgi::BC7_UNORM, &[(8, 8, 8), (4, 4, 8)]);
    let (format, alpha, levels) = CachedImage::parse_payload(&payload, "t").unwrap();
    assert_eq!((format, alpha, levels.len()), (dxgi::BC7_UNORM, 2, 2));
    assert_eq!(levels[0].data.len(), 64);
    assert_eq!(levels[0].row_pitch(dxgi::BC7_UNORM), 2 * 16);
    assert_eq!(levels[1].row_pitch(dxgi::BC7_UNORM), 16);
    let linear = image_payload(dxgi::R8G8B8A8_UNORM, &[(4, 2, 32)]);
    let (_, _, l) = CachedImage::parse_payload(&linear, "t").unwrap();
    assert_eq!(l[0].row_pitch(dxgi::R8G8B8A8_UNORM), 16);

    // A level that overruns the file, trailing bytes, a count past the end.
    let mut short = payload.clone();
    short.truncate(short.len() - 1);
    assert!(CachedImage::parse_payload(&short, "t").unwrap_err().to_string().contains("overruns"));
    let mut extra = payload.clone();
    extra.push(0);
    assert!(CachedImage::parse_payload(&extra, "t").is_err());
    let mut bad = payload;
    bad[8..12].copy_from_slice(&1000u32.to_le_bytes());
    assert!(CachedImage::parse_payload(&bad, "t").is_err());
}

#[test]
fn ap_data_image_cache_prefers_the_exact_hash_then_the_class_then_the_newest() {
    let inst = image_install("img-find");
    let tex = inst.root.join("texture_assets");
    std::fs::create_dir_all(&tex).unwrap();
    let src = tex.join("rock_c.png");
    std::fs::write(&src, b"original pixels").unwrap();
    let sig = sig_of(b"original pixels");
    let stale = "f".repeat(32);
    let pay = image_payload(dxgi::BC7_UNORM_SRGB, &[(4, 4, 8)]);

    put_image(&inst, "Texture_color_mipAvg", "rock_c.png", 0, &sig, &pay);
    put_image(&inst, "Texture_normal_mipAvg_var100", "rock_c.png", 0, &sig, &pay);
    put_image(&inst, "Texture_color_mipAvg", "rock_c.png", 0, &stale, &pay);
    inst.cache.invalidate_index();

    let src_s = src.to_string_lossy();
    let (e, exact) = inst.cache.find(&src_s, Some(ImageClass::Normal), None, 0).unwrap();
    assert!(exact && e.settings_directory == "Texture_normal_mipAvg_var100" && e.hash == sig);
    assert_eq!(e.image_type(), "Texture");
    assert_eq!(e.class_token(), "normal");
    let (e, exact) = inst.cache.find(&src_s, Some(ImageClass::Color), None, 0).unwrap();
    assert!(exact && e.settings_directory == "Texture_color_mipAvg" && e.hash == sig);
    // A class nobody cached falls back to any exact entry.
    assert!(inst.cache.find(&src_s, Some(ImageClass::Lut), None, 0).unwrap().1);
    // A settings folder wins over the class.
    let (e, _) = inst.cache.find(&src_s, Some(ImageClass::Color), Some("texture_normal_mipavg_var100"), 0).unwrap();
    assert_eq!(e.settings_directory, "Texture_normal_mipAvg_var100");

    // Edit the source: no hash matches, the name-only fallback answers (not exact).
    std::fs::write(&src, b"edited pixels").unwrap();
    let (_, exact) = inst.cache.find(&src_s, Some(ImageClass::Color), None, 0).unwrap();
    assert!(!exact);
    // A missing source: also by name.
    let (_, exact) = inst.cache.find(&inst.root.join("gone").join("ROCK_C.PNG").to_string_lossy(), None, None, 0).unwrap();
    assert!(!exact);
    // Another name, another face.
    assert!(inst.cache.find("other.png", None, None, 0).is_none());
    assert!(inst.cache.find(&src_s, None, None, 1).is_none());
    assert_eq!(inst.cache.find_by_source_name("Rock_C.png").len(), 3);

    let img = inst.cache.load(&src_s, Some(ImageClass::Color), None, &Lz4Files).unwrap().unwrap();
    assert_eq!((img.width(), img.height(), img.mip_count(), img.array_size()), (4, 4, 1, 1));
    assert_eq!(img.describe(), "BC7_UNORM_SRGB 4x4 mips 1");
}

#[test]
fn ap_data_image_cache_loads_a_cube_from_any_face_name() {
    let inst = image_install("img-cube");
    let tex = inst.root.join("texture_assets");
    std::fs::create_dir_all(&tex).unwrap();
    let pay = image_payload(dxgi::BC6H_UF16, &[(8, 8, 8), (4, 4, 8)]);
    for (i, suffix) in ["_ft", "_bk", "_lf", "_rt", "_up", "_dn"].iter().enumerate() {
        let name = format!("sky{suffix}.exr");
        std::fs::write(tex.join(&name), name.as_bytes()).unwrap();
        put_image(&inst, "Cube_hdrcolor_mipAvg", &name, i, &sig_of(name.as_bytes()), &pay);
    }
    inst.cache.invalidate_index();
    let from_up = tex.join("sky_up.exr").to_string_lossy().into_owned();
    let cube = inst.cache.load_cube_from_source(&from_up, Some(ImageClass::HdrColor), &Lz4Files).unwrap().unwrap();
    assert!(cube.is_cube);
    assert_eq!((cube.array_size(), cube.mip_count(), cube.dxgi_format), (6, 2, dxgi::BC6H_UF16));
    assert_eq!(cube.cache_paths.len(), 6);
    // D3D11 subresource order is mip + face * mips.
    let order: Vec<(usize, usize)> = cube.subresources().map(|(f, m, _)| (f, m)).take(3).collect();
    assert_eq!(order, vec![(0, 0), (0, 1), (1, 0)]);
    // Without a face the cube is not there.
    std::fs::remove_file(inst.root.join("images/v20/Cube_hdrcolor_mipAvg").join(format!("sky_dn.exr_5_{}.lz4", sig_of(b"sky_dn.exr")))).unwrap();
    inst.cache.invalidate_index();
    assert!(inst.cache.load_cube_from_source(&from_up, None, &Lz4Files).unwrap().is_none());
    assert!(ImageCache::load_cube(&[], &Lz4Files).is_err());
}

#[test]
fn ap_data_82_a_cache_file_written_after_the_index_is_found_once_it_is_invalidated() {
    let inst = image_install("img-invalidate");
    let src = "late_c.png";
    // The first lookup builds the index; it holds nothing for the file written after it.
    assert!(inst.cache.find_by_source_name(src).is_empty());
    let pay = image_payload(dxgi::BC7_UNORM, &[(4, 4, 8)]);
    put_image(&inst, "Texture_color_mipAvg", src, 0, &sig_of(b"late"), &pay);
    assert!(inst.cache.find_by_source_name(src).is_empty(), "the built index does not see a later file");
    inst.cache.invalidate_index();
    let found = inst.cache.find_by_source_name(src);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].settings_directory, "Texture_color_mipAvg");
}

#[test]
fn ap_data_image_cache_indexes_extra_roots_after_its_own() {
    let inst = image_install("img-extra");
    let stock = temp_dir("img-extra-stock");
    let pay = image_payload(dxgi::R8_UNORM, &[(2, 2, 8)]);
    put_image(&inst, "Texture_scalar_mipAvg", "dust.png", 0, &"1".repeat(32), &pay);
    let stock_file = stock.join("Texture_scalar_mipAvg").join(format!("dust.png_0_{}.lz4", "2".repeat(32)));
    write_lz4_literal(&stock_file, &pay);
    let both = ImageCache::new(inst.root.join("images/v20"), inst.root.join("texture_assets"), vec![stock.clone()], Arc::new(ContentSigner));
    let found = both.find_by_source_name("dust.png");
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].hash, "1".repeat(32));
    assert_eq!(found[1].path, stock_file);
    assert_eq!(both.extra_roots(), [stock]);
}

#[test]
fn ap_data_builtin_images_resolve_to_texture_assets_and_load_from_the_cache() {
    let inst = image_install("img-builtin");
    let (path, class) = BuiltinImages::try_resolve(inst.cache.texture_assets_dir(), "$WHITE_diffuse").unwrap();
    assert!(path.ends_with(Path::new("t7_default").join("default_white_255.tif")));
    assert_eq!(class, ImageClass::Color);
    assert!(BuiltinImages::try_resolve(inst.cache.texture_assets_dir(), "$no_such_image").is_none());
    assert_eq!(BuiltinImages::names().count(), 29);
    assert_eq!(BuiltinImages::try_resolve(inst.cache.texture_assets_dir(), "$env_brdf_generic").unwrap().1, ImageClass::DualScalar);

    // $env_brdf_generic as the lighting loads it: the dualscalar cache entry, whatever else is cached for the file.
    let pay = image_payload(dxgi::R8G8_UNORM, &[(64, 64, 16)]);
    put_image(&inst, "Texture_dualscalar_uncomp_mipNone", "env_brdf_generic.tif", 0, &"a".repeat(32), &pay);
    put_image(&inst, "Texture_color_mipAvg", "env_brdf_generic.tif", 0, &"b".repeat(32), &image_payload(dxgi::BC7_UNORM, &[(4, 4, 8)]));
    inst.cache.invalidate_index();
    let img = ap_render_data::lighting::LightingStates::load_env_brdf(&inst.cache, &Lz4Files).unwrap().unwrap();
    assert_eq!((img.dxgi_format, img.width(), img.height()), (dxgi::R8G8_UNORM, 64, 64));
    // A preferred class that is cached wins over the table's class.
    let c = BuiltinImages::load(&inst.cache, "$env_brdf_generic", Some(ImageClass::Color), &Lz4Files).unwrap().unwrap();
    assert_eq!(c.dxgi_format, dxgi::BC7_UNORM);
    // One that is not cached falls back to the table's.
    let d = BuiltinImages::load(&inst.cache, "$env_brdf_generic", Some(ImageClass::Lut), &Lz4Files).unwrap().unwrap();
    assert_eq!(d.dxgi_format, dxgi::R8G8_UNORM);
    assert!(BuiltinImages::load(&inst.cache, "$white", None, &Lz4Files).unwrap().is_none());
}

// ── the stock cache ───────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_data_stock_cache_layout_and_manifests() {
    let root = temp_dir("stock");
    let stock = StockCache::new(&root);
    assert!(stock.xmesh_cache_dir().ends_with(Path::new("xmeshes").join("v39")));
    assert!(stock.xbin_cache_dir().ends_with(Path::new("xbins").join("v1")));
    assert!(stock.image_cache_dir().ends_with(Path::new("images").join("v20")));
    assert!(stock.manifest_dir().ends_with("manifest"));
    assert_eq!(StockManifestLookup::file_name(r#"a<b>c:d"e/f\g|h?i*j"#), "a_b_c_d_e_f_g_h_i_j");
    assert_eq!(StockManifestLookup::file_name("a\u{1}b"), "a_b");
    assert!(stock.manifest_path("xmodel", "mc/x").ends_with(Path::new("manifest").join("xmodel").join("mc_x.json")));

    let write = |type_: &str, name: &str, json: &str| {
        let p = stock.manifest_path(type_, name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, json).unwrap();
    };
    write("xmodel", "gun_a", r#"{"type":"xmodel","name":"gun_a","gdf":"xmodel.gdf","fields":{"filename":"x\\y.xmodel_bin","scale":1.5,"flag":true,"off":false,"gone":null,"n":7}}"#);
    write("material", "global_invisible", r#"{"name":"global_invisible","gdf":"material.gdf","fields":{"materialType":"world"}}"#);
    write("image", "broken", "{ not json");

    let m = stock.manifests();
    let e = m.find("gun_a").unwrap();
    assert_eq!((e.name.as_str(), e.gdf.as_deref()), ("gun_a", Some("xmodel.gdf")));
    assert_eq!(e.fields["filename"], r"x\y.xmodel_bin");
    assert_eq!((e.fields["flag"].as_str(), e.fields["off"].as_str(), e.fields["gone"].as_str(), e.fields["n"].as_str()), ("True", "False", "", "7"));
    assert!(e.fields["scale"].starts_with("1.5"));
    assert!(m.find_typed("gun_a", "XMODEL").is_some());
    assert!(m.find_typed("gun_a", "material").is_none());
    assert!(m.find_typed("gun_a", "weapon").is_none(), "only xmodel, material and image have manifests");
    // A fastfile material is listed under its techset folder; its record is not.
    assert!(m.find_typed("mc/global_invisible", "material").is_some());
    assert!(m.find_typed("global_invisible", "material").is_some());
    assert!(m.find_typed("mc/gun_a", "xmodel").is_none());
    assert!(m.find("broken").is_none(), "a manifest that can't be read is not there");
    assert!(m.find("").is_none());
    assert!(m.find("nothing").is_none());
}

#[test]
fn ap_data_fix_stock_manifest_with_a_non_string_name_is_read_by_the_asset_name() {
    // 0.4.4 let the JSON exception for `"name": 5` escape the lookup (it only caught JsonException and IO errors).
    let root = temp_dir("stock-name");
    let stock = StockCache::new(&root);
    let p = stock.manifest_path("xmodel", "odd");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, r#"{"name":5,"gdf":7,"fields":{"a":"b"}}"#).unwrap();
    let e = stock.manifests().find("odd").unwrap();
    assert_eq!((e.name.as_str(), e.gdf.as_deref(), e.fields["a"].as_str()), ("odd", None, "b"));
}

#[test]
fn ap_data_stock_manifests_are_reread_when_the_file_changes() {
    let root = temp_dir("stock-reread");
    let stock = StockCache::new(&root);
    let p = stock.manifest_path("image", "dust");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, r#"{"name":"dust","fields":{"v":"1"}}"#).unwrap();
    assert_eq!(stock.manifests().find("dust").unwrap().fields["v"], "1");
    std::fs::write(&p, r#"{"name":"dust","fields":{"v":"2"}}"#).unwrap();
    set_mtime(&p, 5_000);
    assert_eq!(stock.manifests().find("dust").unwrap().fields["v"], "2");
    std::fs::remove_file(&p).unwrap();
    assert!(stock.manifests().find("dust").is_none());
}

// ── the model cache locator, over a fake cache pipeline ───────────────────────────────────────────────────────────

/// Keys are content hashes with the inputs mixed in; "conversion" writes a marker payload. Stands in for `hashing` and
/// `conversion`.
#[derive(Default)]
struct Fake {
    log: Arc<Mutex<Vec<String>>>,
    fail: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Params {
    position_priority: f32,
}

impl Params {
    const DEFAULT: Params = Params { position_priority: 10.0 };
}

struct Algo(&'static str);

fn file_sig(p: &Path) -> String {
    sig_of(&std::fs::read(p).unwrap_or_default())
}

impl LocatorBackend for Fake {
    type Params = Params;
    type Algo = Algo;

    fn xmesh_key(&self, bin: &Path, params: &Params, autogen_source: Option<&str>) -> Option<String> {
        let auto = autogen_source.map(|a| file_sig(Path::new(a))).unwrap_or_default();
        Some(sig_of(format!("xmesh {} {} {auto}", file_sig(bin), params.position_priority).as_bytes()))
    }

    fn auto_lod_key(&self, source_bin: &Path, params: &Params, algo: &Algo) -> Option<String> {
        Some(sig_of(format!("xmesh {} {} lodalt-{}", file_sig(source_bin), params.position_priority, algo.0).as_bytes()))
    }

    fn algo_marker(&self, algo: &Algo) -> String {
        match algo.0.rfind('-') {
            Some(d) if d > 0 && d < algo.0.len() - 1 && algo.0[d + 1..].bytes().all(|b| b.is_ascii_digit()) => {
                format!("lod{}{}", algo.0[..1].to_ascii_lowercase(), &algo.0[d + 1..])
            }
            _ => format!("lod-{}", algo.0.to_ascii_lowercase()),
        }
    }

    fn xbin_key(&self, bin: &Path) -> Option<String> {
        Some(file_sig(bin))
    }

    fn xanim_file(&self, q: &XAnimQuery<'_>) -> Option<KeyedFile> {
        let hash = sig_of(format!("xanim {} {} {} {} {}", file_sig(q.anim_bin), q.type_, q.looping, q.use_bones, q.node).as_bytes());
        Some(KeyedFile { file: format!("{}_{hash}_{}_{}.lz4", q.anim_name, q.model_name, file_sig(q.model_bin)), hash })
    }

    fn convert(&self, job: &ConvertJob<'_, Params>, dest: &Path, label: &str, reconvert: bool) -> Result<Converted, String> {
        if self.fail {
            return Err("conversion failed".into());
        }
        if dest.is_file() && !reconvert {
            return Ok(Converted { path: dest.to_path_buf(), origin: CacheOrigin::ApexCache, payload: None });
        }
        let kind = match job {
            ConvertJob::XMesh { percent, .. } => format!("xmesh {percent}"),
            ConvertJob::XBin { .. } => "xbin".to_string(),
            ConvertJob::XAnim(q) => format!("xanim {}", q.anim_name),
        };
        self.log.lock().unwrap().push(format!("{kind} | {label}"));
        let payload = kind.clone().into_bytes();
        write_lz4_literal(dest, &payload);
        Ok(Converted { path: dest.to_path_buf(), origin: CacheOrigin::ApexConverted, payload: Some(payload) })
    }
}

struct World {
    root: PathBuf,
    bin: PathBuf,
    locator: ModelCacheLocator<Fake>,
    ape: PathBuf,
    apex: PathBuf,
    log: Arc<Mutex<Vec<String>>>,
}

fn world(name: &str, policy: CachePolicy, stock: Option<&StockCache>) -> World {
    world_with(name, policy, stock, false)
}

fn world_with(name: &str, policy: CachePolicy, stock: Option<&StockCache>, fail: bool) -> World {
    let root = temp_dir(name);
    let bin = root.join("model_export").join("lodtest").join("lodtest_lod0.xmodel_bin");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, (0..4096).map(|i| (i * 7) as u8).collect::<Vec<u8>>()).unwrap();
    let tools = root.join("share").join("assetconvert").join("ToolsGfx");
    let apex = root.join("apexcache");
    let dirs = CacheDirs {
        ape_xmesh: tools.join("xmeshes").join("v39"),
        ape_xbin: tools.join("xbins").join("v1"),
        ape_xanim: tools.join("xanims").join("v11"),
        apex_xmesh: apex.join("xmeshes").join("v39"),
        apex_xbin: apex.join("xbins").join("v1"),
        apex_xanim: apex.join("xanims").join("v11"),
        model_export: root.join("model_export"),
        xanim_export: root.join("xanim_export"),
    };
    let backend = Fake { log: Arc::default(), fail };
    World { root, bin, ape: dirs.ape_xmesh.clone(), apex: dirs.apex_xmesh.clone(), log: Arc::clone(&backend.log), locator: ModelCacheLocator::new(dirs, backend, policy, stock) }
}

/// Sets a file's modification time to `seconds` after the epoch (the lookups pick the newest by it).
fn set_mtime(path: &Path, seconds: u64) {
    let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)).unwrap();
}

fn blob(path: &Path, bytes: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![0u8; bytes]).unwrap();
}

#[test]
fn ap_data_55_locator_hybrid_auto_lod_file_names_and_lookups() {
    let w = world("loc-hybrid", CachePolicy { convert_missing: false, ..CachePolicy::default() }, None);
    let l = &w.locator;
    let hybrid = Algo("hybrid-1");
    let p = Params::DEFAULT;
    let folder = ModelCacheLocator::<Fake>::xmodel_name(&w.bin);
    assert_eq!(folder, "lodtest_lod0");
    let name = l.auto_lod_file_name(&w.bin, &p, 50, &hybrid).unwrap();
    let stock_key = l.find_xmesh(&w.bin, &p, 50, None);
    assert!(stock_key.is_none());
    assert_eq!(name.file, format!("pct50_lodh1_{}.lz4", name.hash));
    assert_ne!(name.hash, Fake::default().xmesh_key(&w.bin, &p, None).unwrap(), "the hybrid key differs from the stock one");
    assert!(l.auto_lod_file_name(&w.root.join("gone.xmodel_bin"), &p, 50, &hybrid).is_none());

    // Nothing cached, nothing found.
    assert!(l.find_autogen_xmesh(&w.bin, &p, 50, None).is_none() && l.find_autogen_xmesh(&w.bin, &p, 50, Some(&hybrid)).is_none());

    // A hybrid file in APE's folder is never APE's stand-in; it is found for the hybrid.
    blob(&w.ape.join(&folder).join(&name.file), 64);
    assert!(l.find_autogen_xmesh(&w.bin, &p, 50, None).is_none());
    let found = l.find_autogen_xmesh(&w.bin, &p, 50, Some(&hybrid)).unwrap();
    assert_eq!((found.match_kind, found.origin), (CacheMatch::Exact, CacheOrigin::Ape));
    assert_eq!(found.expected_hash.as_deref(), Some(name.hash.as_str()));
    std::fs::remove_file(w.ape.join(&folder).join(&name.file)).unwrap();

    // Without Dragon a stale APE autogen file still shows; with Dragon a stock file is never the hybrid one.
    blob(&w.ape.join(&folder).join("pct50_0123456789abcdef0123456789abcdef.lz4"), 64);
    assert_eq!(l.find_autogen_xmesh(&w.bin, &p, 50, None).unwrap().match_kind, CacheMatch::ByName);
    assert!(l.find_autogen_xmesh(&w.bin, &p, 50, Some(&hybrid)).is_none());

    // The hybrid file in Apex's cache is found exactly; another percent or other priorities are another key.
    blob(&w.apex.join(&folder).join(&name.file), 64);
    let found = l.find_autogen_xmesh(&w.bin, &p, 50, Some(&hybrid)).unwrap();
    assert_eq!((found.match_kind, found.origin), (CacheMatch::Exact, CacheOrigin::ApexCache));
    assert!(found.is_from_apex());
    assert!(l.find_autogen_xmesh(&w.bin, &p, 25, Some(&hybrid)).is_none());
    assert!(l.find_autogen_xmesh(&w.bin, &Params { position_priority: 12.0 }, 50, Some(&hybrid)).is_none());

    // A header-only (interrupted) hybrid file is not a cache.
    blob(&w.apex.join(&folder).join(l.auto_lod_file_name(&w.bin, &p, 25, &hybrid).unwrap().file), 3);
    assert!(l.find_autogen_xmesh(&w.bin, &p, 25, Some(&hybrid)).is_none());

    // A file Dragon reported elsewhere is found through the report, for exactly these inputs.
    let elsewhere = w.root.join("dragon-out").join("lod12.lz4");
    blob(&elsewhere, 64);
    l.remember_auto_lod(&w.bin, &p, 12, &hybrid, &elsewhere);
    assert_eq!(l.find_autogen_xmesh(&w.bin, &p, 12, Some(&hybrid)).unwrap().path, elsewhere);
    std::fs::OpenOptions::new().append(true).open(&w.bin).unwrap().write_all_bytes(b"edit");
    assert!(l.find_autogen_xmesh(&w.bin, &p, 12, Some(&hybrid)).is_none(), "after the source changes, the reported file no longer answers");
}

trait WriteAll {
    fn write_all_bytes(self, b: &[u8]);
}

impl WriteAll for std::fs::File {
    fn write_all_bytes(mut self, b: &[u8]) {
        std::io::Write::write_all(&mut self, b).unwrap();
    }
}

#[test]
fn ap_data_53_locator_order_ape_then_apex_then_convert_then_stale() {
    let w = world("loc-order", CachePolicy::default(), None);
    let l = &w.locator;
    let p = Params::DEFAULT;
    let key = Fake::default().xmesh_key(&w.bin, &p, None).unwrap();
    let file = format!("pct100_{key}.lz4");

    // Nothing anywhere: converted into Apex's cache, with the payload handed back.
    let c = l.find_xmesh(&w.bin, &p, 100, None).unwrap();
    assert_eq!((c.match_kind, c.origin), (CacheMatch::Exact, CacheOrigin::ApexConverted));
    assert_eq!(c.path, w.apex.join("lodtest_lod0").join(&file));
    assert_eq!(c.payload.as_deref(), Some(b"xmesh 100".as_slice()));
    assert_eq!(l.find_xmesh(&w.bin, &p, 100, None).unwrap().origin, CacheOrigin::ApexCache, "the second lookup finds the converted file");
    assert_eq!(w.log.lock().unwrap().len(), 1);

    // APE's exact file wins over Apex's.
    blob(&w.ape.join("lodtest_lod0").join(&file), 64);
    let c = l.find_xmesh(&w.bin, &p, 100, None).unwrap();
    assert_eq!((c.origin, c.match_kind), (CacheOrigin::Ape, CacheMatch::Exact));
    assert!(!c.is_from_apex());

    // An autogen LOD (under 100%) is never converted; with nothing cached there is nothing.
    assert!(l.find_xmesh(&w.bin, &p, 50, None).is_none());
    assert_eq!(w.log.lock().unwrap().as_slice(), ["xmesh 100 | lodtest_lod0.xmodel_bin (100%)"]);

    // The source edited since: the new key is converted again (APE's file is now stale and only the last resort).
    std::fs::OpenOptions::new().append(true).open(&w.bin).unwrap().write_all_bytes(b"edit");
    let c = l.find_xmesh(&w.bin, &p, 100, None).unwrap();
    assert_eq!(c.origin, CacheOrigin::ApexConverted);
    assert_eq!(w.log.lock().unwrap().len(), 2);
}

#[test]
fn ap_data_54_locator_falls_back_to_the_newest_stale_file_when_nothing_converts() {
    let w = world_with("loc-stale", CachePolicy::default(), None, true);
    let l = &w.locator;
    let p = Params::DEFAULT;
    assert!(l.find_xmesh(&w.bin, &p, 100, None).is_none(), "a failed conversion is no answer");
    let dir = w.ape.join("lodtest_lod0");
    blob(&dir.join("pct100_0123456789abcdef0123456789abcdef.lz4"), 64);
    set_mtime(&dir.join("pct100_0123456789abcdef0123456789abcdef.lz4"), 1_000);
    blob(&dir.join("pct100_11111111111111111111111111111111.lz4"), 64);
    set_mtime(&dir.join("pct100_11111111111111111111111111111111.lz4"), 2_000);
    blob(&dir.join("pct100_lodh1_22222222222222222222222222222222.lz4"), 64);
    blob(&dir.join("pct100_header_only.lz4"), 4);
    blob(&dir.join("pct50_33333333333333333333333333333333.lz4"), 64);
    let c = l.find_xmesh(&w.bin, &p, 100, None).unwrap();
    assert_eq!(c.match_kind, CacheMatch::ByName);
    assert!(c.path.ends_with("pct100_11111111111111111111111111111111.lz4"), "{:?}", c.path);
    assert!(l.find_xmesh(&w.bin, &p, 50, None).unwrap().path.ends_with("pct50_33333333333333333333333333333333.lz4"));
    assert!(l.find_xmesh(&w.bin, &p, 12, None).is_none());
    // A source that isn't on disk can only be answered by name.
    blob(&w.ape.join("ghost_lod0").join("pct100_44444444444444444444444444444444.lz4"), 64);
    let c = l.find_xmesh(&w.root.join("model_export").join("ghost_lod0.xmodel_bin"), &p, 100, None).unwrap();
    assert_eq!(c.match_kind, CacheMatch::ByName);
    assert!(c.expected_hash.is_none());
}

#[test]
fn ap_rnd_29_cache_policy_chooses_the_layers() {
    let p = Params::DEFAULT;
    // apex-only: APE's cache is not read, even for the exact file.
    let w = world("loc-pol-apex", CachePolicy::from_env_value(Some("apex-only")), None);
    let file = format!("pct100_{}.lz4", Fake::default().xmesh_key(&w.bin, &p, None).unwrap());
    blob(&w.ape.join("lodtest_lod0").join(&file), 64);
    assert_eq!(w.locator.find_xmesh(&w.bin, &p, 100, None).unwrap().origin, CacheOrigin::ApexConverted);

    // ape-only: nothing is converted and Apex's cache is not read.
    let w = world("loc-pol-ape", CachePolicy::from_env_value(Some(" APE-ONLY ")), None);
    blob(&w.apex.join("lodtest_lod0").join(format!("pct100_{}.lz4", Fake::default().xmesh_key(&w.bin, &p, None).unwrap())), 64);
    assert!(w.locator.find_xmesh(&w.bin, &p, 100, None).is_none());
    assert!(w.log.lock().unwrap().is_empty());

    // no-apex-cache: Apex's file is ignored and converted again over it.
    let w = world("loc-pol-noapex", CachePolicy::from_env_value(Some("no-apex-cache")), None);
    let dest = w.apex.join("lodtest_lod0").join(format!("pct100_{}.lz4", Fake::default().xmesh_key(&w.bin, &p, None).unwrap()));
    blob(&dest, 64);
    assert_eq!(w.locator.find_xmesh(&w.bin, &p, 100, None).unwrap().origin, CacheOrigin::ApexConverted);
    assert_eq!(w.log.lock().unwrap().len(), 1);

    assert_eq!(CachePolicy::from_env_value(None), CachePolicy::default());
    assert_eq!(CachePolicy::from_env_value(Some("whatever")), CachePolicy::default());
    assert_eq!(CachePolicy::from_env_value(Some("apex-only")), CachePolicy { use_ape_cache: false, use_apex_cache: true, convert_missing: true });
    assert_eq!(CachePolicy::from_env_value(Some("ape-only")), CachePolicy { use_ape_cache: true, use_apex_cache: false, convert_missing: false });
}

#[test]
fn ap_data_55_locator_xbin_and_stock_fallbacks() {
    let stock_root = temp_dir("loc-stock-cache");
    let stock = StockCache::new(&stock_root);
    let w = world("loc-xbin", CachePolicy { convert_missing: false, ..CachePolicy::default() }, Some(&stock));
    let l = &w.locator;
    let p = Params::DEFAULT;
    assert!(l.find_xbin(&w.bin).is_none());
    // The stock cache answers by name, after APE's.
    let stock_xbin = stock.xbin_cache_dir().join("lodtest_lod0").join("deadbeef.lz4");
    blob(&stock_xbin, 64);
    let c = l.find_xbin(&w.bin).unwrap();
    assert_eq!((c.path.as_path(), c.match_kind), (stock_xbin.as_path(), CacheMatch::ByName));
    // APE's exact xbin (key = the file's signature) comes first.
    let exact = w.root.join("share/assetconvert/ToolsGfx/xbins/v1/lodtest_lod0").join(format!("{}.lz4", file_sig(&w.bin)));
    blob(&exact, 64);
    let c = l.find_xbin(&w.bin).unwrap();
    assert_eq!((c.path, c.match_kind, c.origin), (exact, CacheMatch::Exact, CacheOrigin::Ape));
    // The same for meshes.
    let stock_mesh = stock.xmesh_cache_dir().join("lodtest_lod0").join("pct100_cafe.lz4");
    blob(&stock_mesh, 64);
    assert_eq!(l.find_xmesh(&w.bin, &p, 100, None).unwrap().path, stock_mesh);
}

#[test]
fn ap_data_53_locator_xanim_files_are_per_model() {
    let w = world("loc-xanim", CachePolicy::default(), None);
    let l = &w.locator;
    let anim_bin = w.root.join("xanim_export").join("walk.xanim_bin");
    std::fs::create_dir_all(anim_bin.parent().unwrap()).unwrap();
    std::fs::write(&anim_bin, b"walk anim").unwrap();
    let q = XAnimQuery {
        anim_name: "walk",
        anim_bin: &anim_bin,
        type_: "delta",
        looping: true,
        use_bones: false,
        node: "",
        model_name: "rig",
        model_bin: &w.bin,
    };
    let c = l.find_xanim("walk", "rig", Some(&q)).unwrap();
    assert_eq!(c.origin, CacheOrigin::ApexConverted);
    assert_eq!(w.log.lock().unwrap().as_slice(), ["xanim walk | walk on rig"]);
    let name = c.path.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("walk_") && name.contains("_rig_"), "{name}");
    assert!(c.path.starts_with(l.dirs().apex_xanim.join("walk")));

    // Another type is another file.
    let q2 = XAnimQuery { type_: "relative", ..q.clone() };
    assert_ne!(l.find_xanim("walk", "rig", Some(&q2)).unwrap().path, c.path);

    // Without sources only APE's newest file for the anim and model answers.
    assert!(l.find_xanim("walk", "rig", None).is_none());
    let ape = l.dirs().ape_xanim.join("walk");
    blob(&ape.join("walk_aaaa_rig_bbbb.lz4"), 64);
    blob(&ape.join("walk_aaaa_other_bbbb.lz4"), 64);
    let c = l.find_xanim("walk", "rig", None).unwrap();
    assert_eq!(c.match_kind, CacheMatch::ByName);
    assert!(c.path.ends_with("walk_aaaa_rig_bbbb.lz4"));
    assert!(l.find_xanim("walk", "missing", None).is_none());
}

#[test]
fn ap_data_56_locator_resolves_gdt_file_values_under_the_export_folders() {
    let root = Path::new(r"C:\bo3\model_export");
    let r = |v: &str| resolve_under(root, v).to_string_lossy().into_owned();
    assert_eq!(r(r"world_war_2\\xmodels\\a\\a_lod0.xmodel_bin"), r"C:\bo3\model_export\world_war_2\xmodels\a\a_lod0.xmodel_bin");
    assert_eq!(r("\"a/b/c.xmodel_bin\""), r"C:\bo3\model_export\a\b\c.xmodel_bin");
    assert_eq!(r(r"  ..\other\x.bin "), r"C:\bo3\other\x.bin");
    assert_eq!(r(r".\a\.\b"), r"C:\bo3\model_export\a\b");
    assert_eq!(r(r"\leading\slash"), r"\leading\slash", "a rooted value is returned as it is");
    assert_eq!(r(r"D:\elsewhere\x.bin"), r"D:\elsewhere\x.bin");
    assert_eq!(r(r"..\..\..\..\..\up"), r"C:\up", "never above the drive root");
}

#[test]
fn ap_data_45_cache_readers_take_fixed_strings_nul_terminated_and_ascii() {
    // char[128] fields: the text before the first NUL; a byte above 0x7f reads as '?' like .NET's ASCII decoder; no
    // NUL means the whole field.
    let field = |bytes: &[u8]| {
        let mut b = [0u8; 128];
        b[..bytes.len()].copy_from_slice(bytes);
        b
    };
    let mut xbin = 3u32.to_le_bytes().to_vec();
    xbin.extend_from_slice(&field(b"mtl_ab\0garbage after the nul"));
    xbin.extend_from_slice(&field(&[b'c', 0xE9, b'd']));
    xbin.extend_from_slice(&[b'z'; 128]);
    let names = XBinCache::parse(&xbin, "xbin").unwrap();
    assert_eq!(names[0], "mtl_ab");
    assert_eq!(names[1], "c?d");
    assert_eq!(names[2].len(), 128);
    // A count whose elements cannot fit in what is left is refused before anything is allocated.
    let mut lying = 1000u32.to_le_bytes().to_vec();
    lying.extend_from_slice(&[0; 128]);
    let e = XBinCache::parse(&lying, "xbin").unwrap_err().to_string();
    assert!(e.contains("count 1000 x 128 B") && e.contains("exceeds the remaining 128 bytes"), "{e}");
    // A read past the end names the offset.
    let e = XBinCache::parse(&[1, 0], "short.xbin").unwrap_err().to_string();
    assert!(e.starts_with("short.xbin: read of 4 bytes at 0x0 runs past the end (length 2)"), "{e}");
}

#[test]
fn ap_data_69_bone_buffer_is_1024_bones_of_64_bytes_with_columns_as_rows() {
    use ap_render_data::assets::math::Mat4;
    use ap_render_data::assets::BoneBuffer;
    assert_eq!((BoneBuffer::MAX_BONES, BoneBuffer::BYTES_PER_BONE, BoneBuffer::SIZE_IN_BYTES), (1024, 64, 65536));
    let mut m = Mat4::IDENTITY;
    for (r, row) in m.m.iter_mut().enumerate() {
        for (c, cell) in row.iter_mut().enumerate() {
            *cell = (r * 10 + c) as f32;
        }
    }
    let packed = BoneBuffer::pack(&[m]).unwrap();
    assert_eq!(packed.len(), 1024 * 16);
    // Row r of the float3x4 is column r of M: M1r, M2r, M3r, M4r. The fourth float of the bone's 16 (extra) stays 0.
    assert_eq!(&packed[..16], [0.0, 10.0, 20.0, 30.0, 1.0, 11.0, 21.0, 31.0, 2.0, 12.0, 22.0, 32.0, 0.0, 0.0, 0.0, 0.0]);
    assert!(packed[16..].iter().all(|f| *f == 0.0), "unused bones stay zero");
    // More than 1024 bones does not fit.
    let e = BoneBuffer::pack(&vec![Mat4::IDENTITY; 1025]).unwrap_err().to_string();
    assert!(e.contains("1024"), "{e}");
    assert_eq!(BoneBuffer::pack(&vec![Mat4::IDENTITY; 1024]).unwrap().len(), 1024 * 16);
    // The bind pose is the identity skin.
    let id = BoneBuffer::identity(3);
    assert_eq!(&id[..12], [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    assert_eq!(&id[48..60], [0.0; 12], "bone 3 is past the three asked for");
    assert_eq!(BoneBuffer::identity(5000)[1023 * 16], 1.0, "capped at 1024");
    // Skin = inverse(bind) * pose: a pose that moves the bind by (2, 0, 0) skins to that translation.
    let bind = Mat4::from_quat(ap_render_data::assets::math::Quat::IDENTITY).with_translation(ap_render_data::assets::math::Vec3::new(0.0, 5.0, 0.0));
    let pose = bind.with_translation(ap_render_data::assets::math::Vec3::new(2.0, 5.0, 0.0));
    let skin = BoneBuffer::skinning_matrices(&[bind], &[pose]);
    assert_eq!(skin[0].m[3], [2.0, 0.0, 0.0, 1.0]);
}

#[test]
fn ap_data_53_the_real_backend_keys_with_the_cache_pipeline_and_a_failed_conversion_is_no_answer() {
    use ap_render_data::assets::ToolsGfxBackend;
    use ap_render_data::conversion::{ApexToolsGfxCache, ConversionLog};
    use ap_render_data::hashing::{AutoLodAlgo, XModelLodParameters, xanim_hash, xmesh_hash};

    let root = temp_dir("real-backend");
    let apex = Arc::new(ApexToolsGfxCache::new(root.join("apexcache")));
    let bin = root.join("model_export").join("props").join("Rock_LOD0.xmodel_bin");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"not an xmodel_bin").unwrap();
    let sig = apex.signatures().file_signature(&bin).unwrap();
    let p = XModelLodParameters::default();

    let backend = ToolsGfxBackend::new(Arc::clone(&apex), ConversionLog::new());
    assert_eq!(backend.xmesh_key(&bin, &p, None), Some(xmesh_hash(sig, p, None, None).to_file_name()));
    assert_eq!(backend.xbin_key(&bin), Some(sig.to_file_name()));
    assert_eq!(backend.xbin_key(&root.join("nope.xmodel_bin")), None, "a source that can't be read has no key");
    let hybrid = AutoLodAlgo::new("hybrid-1").unwrap();
    assert_eq!(backend.auto_lod_key(&bin, &p, &hybrid), Some(xmesh_hash(sig, p, None, Some(&hybrid)).to_file_name()));
    assert_eq!(backend.algo_marker(&hybrid), "lodh1");
    // An autogen source's path and signature are chained in.
    let lod0 = root.join("lod0.xmodel_bin");
    std::fs::write(&lod0, b"lod zero").unwrap();
    let lod0_s = lod0.to_string_lossy().into_owned();
    let with_auto = backend.xmesh_key(&bin, &p, Some(&lod0_s)).unwrap();
    assert_eq!(with_auto, xmesh_hash(sig, p, Some((&lod0_s, apex.signatures().file_signature(&lod0).unwrap())), None).to_file_name());
    assert_ne!(Some(with_auto), backend.xmesh_key(&bin, &p, None));

    let anim_bin = root.join("walk.xanim_bin");
    std::fs::write(&anim_bin, b"walk").unwrap();
    let q = XAnimQuery { anim_name: "walk", anim_bin: &anim_bin, type_: "delta", looping: true, use_bones: false, node: "", model_name: "rock", model_bin: &bin };
    let keyed = backend.xanim_file(&q).unwrap();
    let anim_hash = xanim_hash(apex.signatures().file_signature(&anim_bin).unwrap(), "delta", true, false, "");
    assert_eq!(keyed.hash, anim_hash.to_file_name());
    assert_eq!(keyed.file, format!("walk_{}_rock_{}.lz4", anim_hash.to_file_name(), sig.to_file_name()));

    // The locator over it: the folder is the lower-cased stem; the junk file cannot convert, so nothing is found, and
    // the failure is in the log (not in the install).
    let dirs = ap_render_data::assets::CacheDirs::for_install(&root, &apex);
    assert!(dirs.ape_xmesh.ends_with(Path::new("share/assetconvert/ToolsGfx/xmeshes/v39")) && dirs.apex_xmesh.starts_with(apex.root()));
    let locator = ModelCacheLocator::new(dirs, backend, CachePolicy::default(), None);
    assert!(locator.find_xmesh(&bin, &p, 100, None).is_none());
    let events = locator.backend().log().events();
    assert_eq!(events.len(), 1);
    assert!(events[0].error.is_some() && events[0].asset == "Rock_LOD0.xmodel_bin (100%)", "{events:?}");
    assert!(!root.join("share").exists(), "nothing is written into the install");
}

#[test]
fn ap_data_73_the_image_cache_matches_hashes_made_by_the_real_signer() {
    use ap_render_data::conversion::ApexToolsGfxCache;
    let root = temp_dir("real-signer");
    let apex = ApexToolsGfxCache::new(root.join("apexcache"));
    let src = root.join("texture_assets").join("rock_c.png");
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    std::fs::write(&src, b"pixels").unwrap();
    let hash = apex.signatures().file_signature(&src).unwrap().to_file_name();
    let dir = root.join("images").join("v20").join("Texture_color_mipAvg");
    let pay = image_payload(dxgi::BC7_UNORM_SRGB, &[(4, 4, 8)]);
    write_lz4_literal(&dir.join(format!("rock_c.png_0_{hash}.lz4")), &pay);
    write_lz4_literal(&dir.join(format!("rock_c.png_0_{}.lz4", "e".repeat(32))), &pay);
    let signer: Arc<dyn FileSigner> = Arc::new(ap_render_data::hashing::Signatures::in_memory());
    let cache = ImageCache::new(root.join("images/v20"), root.join("texture_assets"), Vec::new(), signer);
    let (e, exact) = cache.find(&src.to_string_lossy(), None, None, 0).unwrap();
    assert!(exact && e.hash == hash, "{} vs {hash}", e.hash);
}
