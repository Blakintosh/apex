//! Lighting: the LED reader's guards, the four preview lighting states built from a synthetic LED and SSI asset, and the
//! sun and exposure maths (Apex.Render.Data `LedFile`, `LightingStates`, `SunParameters`; parity AP-RND-21, AP-RND-15,
//! AP-PREV-42). The C# comparison over the same files is in `scene_golden.rs`.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, reason = "a test fails by panicking")]

mod scene_support;

use std::collections::HashMap;

use ap_render_data::assets::gdt::{GdtEntry, GdtLookup};
use ap_render_data::assets::math::Vec3;
use ap_render_data::lighting::states::{srgb_to_linear, ssi_entries};
use ap_render_data::lighting::{LedFile, LightingStates, PreviewLightState, SunParameters};
use scene_support::*;

fn f(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn led() -> LedFile {
    LedFile::parse(&fixture("scene.led"), "scene.led").expect("the synthetic LED parses")
}

fn ssi() -> HashMap<String, GdtEntry> {
    ssi_entries(&fixture("ssi.gdt"), "ssi.gdt")
}

#[test]
fn ap_data_led_header_is_checked() {
    let good = fixture("scene.led");
    assert!(LedFile::parse(&good, "x").is_ok());
    let err = |b: &[u8]| LedFile::parse(b, "x.led").unwrap_err().to_string();
    assert!(err(b"").contains("not an LED file"));
    assert!(err(&good[..11]).contains("not an LED file"));
    let mut bad_tag = good.clone();
    bad_tag[3] = 1;
    assert!(err(&bad_tag).contains("not an LED file"));
    let mut bad_version = good.clone();
    bad_version[4..8].copy_from_slice(&28u32.to_le_bytes());
    assert_eq!(err(&bad_version), "x.led: LED version 28, expected 29.");
    // A cut anywhere is an error naming where, never a panic.
    for cut in (12..good.len()).step_by(37) {
        assert!(LedFile::parse(&good[..cut], "x.led").is_err(), "cut at {cut}");
    }
}

#[test]
fn ap_data_led_a_volumes_lump_must_be_read_to_its_end() {
    let good = fixture("scene.led");
    let led = LedFile::parse(&good, "x").unwrap();
    assert_eq!(led.volumes.len(), 1);
    assert_eq!(led.lumps["volumes"].version, 3);
    assert_eq!(led.lumps["other"].data, vec![1, 2, 3]);
    // Grow the volumes lump by a byte (and its length prefix): "parsed N of N+1 bytes".
    let at = good.windows(7).position(|w| w == b"volumes").unwrap() + 7 + 4;
    let mut grown = good.clone();
    let len = u32::from_le_bytes(grown[at..at + 4].try_into().unwrap());
    grown[at..at + 4].copy_from_slice(&(len + 1).to_le_bytes());
    grown.push(0);
    let e = LedFile::parse(&grown, "x.led").unwrap_err().to_string();
    assert!(e.contains("volumes lump parsed") && e.contains("of"), "{e}");
}

#[test]
fn ap_data_led_without_a_volumes_lump_has_no_volumes() {
    let mut b = Vec::new();
    b.extend_from_slice(b"LED\0");
    b.extend_from_slice(&29u32.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes()); // empty export info
    b.extend_from_slice(&0u32.to_le_bytes()); // no lumps
    let led = LedFile::parse(&b, "x").unwrap();
    assert!(led.volumes.is_empty() && led.lumps.is_empty() && led.export_info.is_empty());
    let e = LightingStates::from_led(led, None, None).unwrap_err().to_string();
    assert_eq!(e, "assetviewer.led has no volume/probe.");
}

#[test]
fn ap_data_fix_led_probe_blend_count_with_the_high_bit_set_is_refused() {
    // 0.4.4 read the count as a signed int, so 0x80000001 moved the cursor backwards by ~1.2 GB and the lump parsed
    // garbage (or failed with an unrelated message) instead of saying what was wrong.
    let good = fixture("scene.led");
    let blend_at = good.len() - 648;
    assert_eq!(u32::from_le_bytes(good[blend_at..blend_at + 4].try_into().unwrap()), 1, "the fixture's blend count is where the test expects");
    let mut bad = good;
    bad[blend_at..blend_at + 4].copy_from_slice(&0x8000_0001u32.to_le_bytes());
    let e = LedFile::parse(&bad, "x.led").unwrap_err().to_string();
    assert!(e.contains("probe blend count 2147483649"), "{e}");
}

#[test]
fn ap_data_fix_led_vector_lengths_that_overflow_are_errors_not_allocations() {
    // A count of u32::MAX elements is refused by the bounds check before anything is allocated.
    let good = fixture("scene.led");
    let at = good.windows(5).position(|w| w == b"other").unwrap() + 5 + 4; // the "other" lump's byte count
    let mut bad = good;
    bad[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(LedFile::parse(&bad, "x.led").is_err());
}

#[test]
fn ap_rnd_21_lighting_states_come_from_the_leds_state_mask_and_the_ssi_assets() {
    let states = LightingStates::from_led(led(), Some(&ssi()), None).unwrap();
    // The synthetic LED has states 0, 1 and 3 (mask 0b1011); the preset for the missing Sunset is just not there.
    let kinds: Vec<_> = states.states.iter().map(|s| s.state).collect();
    assert_eq!(kinds, vec![PreviewLightState::Morning, PreviewLightState::Day, PreviewLightState::Night]);
    assert!(states.get(PreviewLightState::Sunset).is_none());

    let morning = states.get(PreviewLightState::Morning).unwrap();
    assert_eq!(morning.ssi_name, "synthetic_morning");
    let sun = morning.sun.as_ref().expect("the SSI is in ssi.gdt");
    assert_eq!((sun.pitch, sun.yaw, sun.stops, sun.bounce_count), (37.5, -120.25, 1.75, 4));
    assert!(sun.enable_sun && sun.dynamic_shadow);
    assert_eq!(sun.skybox_model, "skybox_synth");

    // The state with no SSI asset (the LED names synthetic_night, ssi.gdt has one, so use a trimmed GDT).
    let mut trimmed = ssi();
    trimmed.remove("SYNTHETIC_NIGHT");
    let states = LightingStates::from_led(led(), Some(&trimmed), None).unwrap();
    let night = states.get(PreviewLightState::Night).unwrap();
    assert!(night.sun.is_none() && night.exposure().is_none());
    assert_eq!(night.ssi_name, "synthetic_night");
}

#[test]
fn ap_rnd_21_ssi_names_ignore_case_and_the_last_entry_wins_then_a_lookup_fills_in() {
    let text = "{\r\n\"A_State\" ( \"ssi.gdf\" ) { \"stops\" \"1\" }\r\n\"a_state\" ( \"ssi.gdf\" ) { \"stops\" \"2\" }\r\n}\r\n";
    let e = ssi_entries(text.as_bytes(), "t.gdt");
    assert_eq!(e.len(), 1);
    assert_eq!(e["A_STATE"].fields["stops"], "2");

    struct Other;
    impl GdtLookup for Other {
        fn find(&self, name: &str) -> Option<GdtEntry> {
            (name == "synthetic_day").then(|| GdtEntry {
                name: name.into(),
                gdf: Some("ssi.gdf".into()),
                parent: None,
                fields: [("stops".to_string(), "9".to_string())].into(),
                source_file: "other.gdt".into(),
            })
        }
    }
    // ssi.gdt first, then the host's lookup for what it lacks.
    let mut only_morning = ssi();
    only_morning.retain(|k, _| k == "SYNTHETIC_MORNING");
    let states = LightingStates::from_led(led(), Some(&only_morning), Some(&Other)).unwrap();
    assert_eq!(states.get(PreviewLightState::Morning).unwrap().sun.as_ref().unwrap().stops, 1.75);
    assert_eq!(states.get(PreviewLightState::Day).unwrap().sun.as_ref().unwrap().stops, 9.0);
    assert!(states.get(PreviewLightState::Night).unwrap().sun.is_none());
    // The typed lookup refuses an entry of another type.
    struct WrongType;
    impl GdtLookup for WrongType {
        fn find(&self, name: &str) -> Option<GdtEntry> {
            Some(GdtEntry { name: name.into(), gdf: Some("xmodel.gdf".into()), parent: None, fields: HashMap::new(), source_file: String::new() })
        }
    }
    let states = LightingStates::from_led(led(), None, Some(&WrongType)).unwrap();
    assert!(states.states.iter().all(|s| s.sun.is_none()));
}

#[test]
fn ap_rnd_21_the_probe_feeds_the_uploads() {
    let states = LightingStates::from_led(led(), Some(&ssi()), None).unwrap();
    let p = states.get(PreviewLightState::Day).unwrap();
    // The 188-byte config: voxel dims (4, 4, 2), reflection face 16.
    assert_eq!(p.probe_config.voxel_dimensions, (4, 4, 2));
    let vols = p.probe_volumes();
    assert_eq!(vols.map(|v| (v.width, v.height, v.depth)), [(4, 4, 4); 3]);
    assert_eq!((vols[0].row_pitch(), vols[0].slice_pitch()), (16, 16));
    assert_eq!(vols[0].data.len(), 48);
    let refl = p.reflection();
    assert_eq!((refl.face_size, refl.mip_count(), refl.row_pitch(0), refl.row_pitch(1), refl.row_pitch(5)), (16, 2, 64, 32, 16));
    // t40 is mip 0 of the sun shadow tree.
    assert_eq!(p.sun_shadow_tree(), [2, 2, 3, 4, 5]);
    assert_eq!(p.sun_shadow_tree_dimension_in_tiles().x, 4.0);
    assert_eq!((p.global_probe_exposure(), p.average_global_probe_color()), (2.5, Vec3::new(0.25, 0.5, 0.75)));
}

#[test]
fn ap_rnd_21_global_probe_data_is_the_boxs_centre_relative_to_the_camera() {
    let states = LightingStates::from_led(led(), Some(&ssi()), None).unwrap();
    let p = states.get(PreviewLightState::Morning).unwrap();
    // origin (1,2,3), centre (4,5,6), extents (10,20,30): the box is origin-relative +/- (centre - origin).
    let c = &p.probe_config;
    assert_eq!(c.extent_positive(), Vec3::new(13.0, 23.0, 33.0));
    assert_eq!(c.extent_negative(), Vec3::new(7.0, 17.0, 27.0));
    let d = p.global_probe_data(Vec3::new(1.0, 1.0, 1.0));
    // centre - camera, 1 / (pos + neg), (N - 1) / T, 0.5 / T with N = (4, 4, 2) and T = (4, 4, 4).
    assert_eq!(d, [3.0, 4.0, 5.0, 1.0 / 20.0, 1.0 / 40.0, 1.0 / 60.0, 0.75, 0.75, 0.25, 0.125, 0.125, 0.125]);
}

#[test]
fn ap_rnd_15_exposure_is_the_probe_exposure_clamped_by_the_ssi() {
    let sun = SunParameters::from_gdt("s", &f(&[("evmin", "-3"), ("evmax", "6")]));
    // 2^(clamp(log2(P) + 5, evmin, evmax) - 3)
    assert_eq!(sun.exposure_for(1.0), 4.0);
    assert_eq!(sun.exposure_for(0.5), 2.0);
    assert_eq!(sun.exposure_for(1e-9), 2f32.powi(-6));
    assert_eq!(sun.exposure_for(1e9), 8.0);
    let states = LightingStates::from_led(led(), Some(&ssi()), None).unwrap();
    let morning = states.get(PreviewLightState::Morning).unwrap();
    assert_eq!(morning.exposure(), Some(morning.sun.as_ref().unwrap().exposure_for(1.5)));
}

#[test]
fn ap_rnd_21_sun_colour_direction_and_scale_follow_gfx_load_ssi() {
    let ssi = ssi();
    let sun = SunParameters::from_gdt("m", &ssi["SYNTHETIC_MORNING"].fields);
    // intensity 2^stops, colour = sRGB -> linear times intensity, specular scale 2^spec_comp.
    assert_eq!(sun.intensity(), 2f32.powf(1.75));
    assert_eq!(sun.linear_color().x, 1.0);
    assert!((sun.linear_color().y - 0.603_83).abs() < 1e-4 && (sun.linear_color().z - 0.263_27).abs() < 1e-4, "{:?}", sun.linear_color());
    assert_eq!(sun.color().x, sun.intensity());
    assert_eq!(sun.spec_scale(), 2f32.powf(-0.5));
    // wldDir = (-cosP cosY, -cosP sinY, sinP): the direction to the sun.
    let d = SunParameters::world_direction_for(90.0, 0.0);
    assert!(d.x.abs() < 1e-6 && d.y.abs() < 1e-6 && d.z == 1.0);
    let d = SunParameters::world_direction_for(0.0, 0.0);
    assert_eq!((d.x, d.z), (-1.0, 0.0));
    assert!((SunParameters::world_direction_for(33.0, 77.0).length() - 1.0).abs() < 1e-6);
    // The spec scale is capped at the half-float maximum.
    let hot = SunParameters::from_gdt("h", &f(&[("spec_comp", "90")]));
    assert_eq!(hot.spec_scale(), 65504.0);
    // Missing and unreadable values read as 0 / white, the bounce count is held to 1..=10.
    let bare = SunParameters::from_gdt("b", &HashMap::new());
    assert_eq!((bare.pitch, bare.stops, bare.color_srgb, bare.bounce_count, bare.enable_sun), (0.0, 0.0, Vec3::new(1.0, 1.0, 1.0), 1, false));
    let rough = SunParameters::from_gdt("r", &f(&[("colorSRGB", "x 0.5"), ("bounceCount", "99"), ("stops", "lots")]));
    assert_eq!((rough.color_srgb, rough.bounce_count, rough.stops), (Vec3::new(0.0, 0.5, 0.0), 10, 0.0));
    // sRGB: below the knee it is linear, above it the 2.4 power, and it clamps.
    assert_eq!(srgb_to_linear(0.0), 0.0);
    assert!((srgb_to_linear(0.04) - 0.04 / 12.92).abs() < 1e-12);
    assert!((srgb_to_linear(0.5) - 0.214_041_14).abs() < 1e-7);
    assert_eq!((srgb_to_linear(-3.0), srgb_to_linear(7.0)), (0.0, 1.0));
    // The sky turns with the sun's yaw.
    let r = SunParameters::from_gdt("y", &f(&[("yaw", "90")])).sky_rotation();
    assert!((r.x - 1.0).abs() < 1e-6 && r.y.abs() < 1e-6);
}

#[test]
fn ap_prev_42_the_four_preview_states_are_in_apes_order() {
    use PreviewLightState::*;
    assert_eq!(PreviewLightState::ALL, [Morning, Day, Sunset, Night]);
    assert_eq!([Morning as u8, Day as u8, Sunset as u8, Night as u8], [0, 1, 2, 3]);
}

#[test]
fn ap_data_lighting_paths_are_the_installs_led_and_ssi() {
    let root = std::path::Path::new("root");
    assert!(LightingStates::led_path(root).ends_with(std::path::Path::new("share").join("raw").join("maps").join("mp").join("assetviewer.led")));
    assert!(LightingStates::ssi_gdt_path(root).ends_with(std::path::Path::new("source_data").join("ssi.gdt")));
    // A missing LED is an io error naming the file.
    let e = LightingStates::load(&root.join("nothing.led"), None, None).unwrap_err().to_string();
    assert!(e.contains("nothing.led"), "{e}");
}

#[test]
fn ap_data_lighting_states_load_from_files() {
    let dir = temp_dir("lighting-load");
    std::fs::write(dir.join("a.led"), fixture("scene.led")).unwrap();
    std::fs::write(dir.join("ssi.gdt"), fixture("ssi.gdt")).unwrap();
    let states = LightingStates::load(&dir.join("a.led"), Some(&dir.join("ssi.gdt")), None).unwrap();
    assert_eq!(states.states.len(), 3);
    assert!(states.states.iter().all(|s| s.sun.is_some()));
    // An ssi.gdt that isn't there is just not consulted.
    let states = LightingStates::load(&dir.join("a.led"), Some(&dir.join("nope.gdt")), None).unwrap();
    assert!(states.states.iter().all(|s| s.sun.is_none()));
}
