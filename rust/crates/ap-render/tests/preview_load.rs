//! How a preview loads, over a real Black Ops III install read-only (AP-PREV-19, -21, -22, -23, -26): the anim file a value
//! names, the clip from APE's cache or the raw export, parity mode, `useBones` export against cache, and the hands and gun
//! a viewmodel picks. Skipped unless `APEX_TEST_BO3` names the install; it needs the AN-94's `vm_an94_t7_ads_*` anims, its
//! skeleton and view gun, and writes nothing there (the converted caches go to a temp folder).

// allow: a skipped test says why.
#![allow(clippy::print_stderr)]
// allow: the helpers of a test fail it the way the test itself does.
#![allow(clippy::expect_used, clippy::panic)]
#![cfg(windows)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ap_render::data::{DataOptions, RenderData};
use ap_render::preview::compose::{self, ClipOrigin, PreviewData, ViewmodelChoice};
use ap_render::preview::files::{ANIM_EXTENSIONS, resolve_file};
use ap_render::preview::load::{self, AnimRequest, Outcome};
use ap_render::preview::lookup::OverlayLookup;
use ap_render::preview::reuse::PreparedCache;
use ap_render::preview::weapons::WeaponLookup;
use ap_render_data::assets::gdt::GdtLookup as _;

const ANIM: &str = "vm_an94_t7_ads_acog_down";
const ANIM_FILE: &str = "tbd\\\\ar_an94\\\\vm_an94_t7_ads_acog_down.xanim_bin";
const SKELETON: &str = "tbd\\an94\\wpn_t7_loot_ar_an94_skeleton.xmodel_bin";
const GUN: &str = "wpn_t7_loot_ar_an94_view";

struct Fixture {
    pd: PreviewData,
    _cache: tempfile::TempDir,
}

fn open() -> Option<Fixture> {
    let root = PathBuf::from(std::env::var_os("APEX_TEST_BO3")?);
    if !root.join("xanim_export").join("tbd").join("ar_an94").is_dir() {
        eprintln!("the install has no AN-94 anims; skipped");
        return None;
    }
    let cache = tempfile::tempdir().expect("temp cache");
    let data = Arc::new(
        RenderData::open(&root, DataOptions { apex_cache_root: Some(cache.path().to_path_buf()), ..DataOptions::default() }).expect("install data"),
    );
    let lookup = OverlayLookup::for_install(&root);
    Some(Fixture { pd: PreviewData { data, lookup, cache: Arc::new(PreparedCache::default()), weapons: Arc::new(WeaponLookup::default()) }, _cache: cache })
}

fn fields(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
}

fn an94(extra: &[(&str, &str)]) -> HashMap<String, String> {
    let mut f = fields(&[("filename", ANIM_FILE), ("model", SKELETON), ("type", "relative"), ("looping", "0"), ("useBones", "0")]);
    for (k, v) in extra {
        f.insert((*k).to_owned(), (*v).to_owned());
    }
    f
}

fn raw_path(fx: &Fixture) -> Option<PathBuf> {
    load::anim_file(&fx.pd, ANIM_FILE)
}

fn no_cancel() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

#[test]
fn ap_prev_21_the_anim_file_is_resolved_with_its_extension_and_doubled_backslashes() {
    let Some(fx) = open() else { return };
    let path = raw_path(&fx).expect("the anim's export");
    assert!(path.is_file());
    assert!(path.to_string_lossy().to_lowercase().ends_with("vm_an94_t7_ads_acog_down.xanim_bin"));
    // The same file with the extension left off, or in another case, or by the other candidate extension.
    let root = &fx.pd.data.install.root;
    let me = &fx.pd.data.install.xanim_export;
    assert_eq!(resolve_file(root, me, "tbd\\ar_an94\\vm_an94_t7_ads_acog_down", &ANIM_EXTENSIONS), Some(path.clone()));
    assert_eq!(resolve_file(root, me, "TBD/AR_AN94/vm_an94_t7_ads_acog_down.XANIM_BIN", &ANIM_EXTENSIONS).map(|p| p.to_string_lossy().to_lowercase()), Some(path.to_string_lossy().to_lowercase()));
    assert!(load::anim_file(&fx.pd, "tbd\\ar_an94\\no_such_anim.xanim_bin").is_none());
}

#[test]
fn ap_prev_21_the_clip_is_the_cache_when_the_model_has_one_else_the_raw_export() {
    let Some(fx) = open() else { return };
    let raw = raw_path(&fx);
    // With a model file the cache is looked up first; whichever answers, the origin says so.
    let with_model = compose::load_clip(&fx.pd, ANIM, &an94(&[]), raw.as_deref()).expect("a clip");
    match with_model.origin {
        ClipOrigin::Cache => assert!(with_model.description.starts_with("xanim cache"), "{}", with_model.description),
        ClipOrigin::RawExport => assert!(with_model.description.starts_with("export file"), "{}", with_model.description),
    }
    assert!(with_model.clip.frame_count() > 1);
    // No model file: there is no cache key, so the raw export plays, in its own words.
    let without = compose::load_clip(&fx.pd, ANIM, &an94(&[("model", "")]), raw.as_deref()).expect("the raw clip");
    assert_eq!(without.origin, ClipOrigin::RawExport);
    assert!(without.description.starts_with("export file"), "{}", without.description);
    assert_eq!(without.file.as_deref().map(str::to_lowercase).as_deref(), Some("vm_an94_t7_ads_acog_down.xanim_bin"));
    // Neither a cache nor an export: it fails rather than playing nothing.
    assert!(compose::load_clip(&fx.pd, "no_such_anim_zz", &an94(&[("model", ""), ("filename", "")]), None).is_err());
}

#[test]
fn ap_prev_22_use_bones_off_plays_the_export_as_authored_and_use_bones_on_or_additive_keep_the_cache() {
    let Some(fx) = open() else { return };
    let raw = raw_path(&fx);
    let authored = compose::load_authored_clip(&fx.pd, ANIM, &an94(&[("useBones", "0")]), raw.as_deref()).expect("clip");
    assert_eq!(authored.origin, ClipOrigin::RawExport);
    assert!(authored.description.starts_with("authored motion"), "{}", authored.description);
    for (key, value) in [("useBones", "1"), ("type", "additive")] {
        let kept = compose::load_authored_clip(&fx.pd, ANIM, &an94(&[(key, value)]), raw.as_deref()).expect("clip");
        assert!(!kept.description.starts_with("authored motion"), "{key}={value}: {}", kept.description);
    }
    // A missing export falls back to whatever the cache holds (or fails when there is none either).
    let no_export = compose::load_authored_clip(&fx.pd, ANIM, &an94(&[]), None);
    if let Ok(c) = no_export {
        assert_eq!(c.origin, ClipOrigin::Cache);
    }
}

fn request<'a>(fields: &'a HashMap<String, String>, choice: &'a ViewmodelChoice, parity: bool) -> AnimRequest<'a> {
    AnimRequest { name: ANIM, fields, anim_file: ANIM_FILE, choice, parity }
}

#[test]
fn ap_prev_21_parity_mode_plays_apes_own_way_on_one_model_with_no_gun_and_says_so() {
    let Some(fx) = open() else { return };
    // The skeleton has no geometry, so APE's way needs a previewModel to draw: the gun stands in for one.
    let f = an94(&[("previewModel", GUN)]);
    if fx.pd.data.gdt.find_typed(GUN, "xmodel").is_none() {
        eprintln!("the GDTs do not hold {GUN}; skipped");
        return;
    }
    let choice = ViewmodelChoice::default();
    let Outcome::Ready(parity) = load::load_anim(&fx.pd, &request(&f, &choice, true), &no_cancel()) else { panic!("parity load did not finish") };
    assert_eq!(parity.caption.as_deref(), Some(load::PARITY_CAPTION));
    assert!(parity.rig.is_none(), "APE's way has no merged rig");
    assert!(parity.attached.is_empty(), "single model, no gun");
    let Outcome::Ready(composed) = load::load_anim(&fx.pd, &request(&f, &choice, false), &no_cancel()) else { panic!("composed load did not finish") };
    assert!(composed.rig.is_some(), "the composed viewmodel shares one rig");
    assert_ne!(composed.caption.as_deref(), Some(load::PARITY_CAPTION));
}

#[test]
fn ap_prev_26_an_anim_on_a_model_with_no_geometry_and_nothing_else_to_draw_says_so() {
    let Some(fx) = open() else { return };
    // `none` takes the gun away, no hands are chosen or found for this skeleton file: only the skeleton is left.
    let choice = ViewmodelChoice { gun: Some("none".into()), ..ViewmodelChoice::default() };
    let f = an94(&[]);
    match load::load_anim(&fx.pd, &request(&f, &choice, false), &no_cancel()) {
        Outcome::Failed(failure) => {
            assert!(failure.error.ends_with("is a skeleton without geometry: set previewModel to see the animation on viewhands."), "{}", failure.error);
            assert!(failure.error.to_lowercase().starts_with("wpn_t7_loot_ar_an94_skeleton.xmodel_bin"), "{}", failure.error);
        }
        // Hands were found for the skeleton through its sibling anims: then there is geometry to show.
        Outcome::Ready(ready) => assert!(ready.drawn_hands.is_some(), "no geometry, no hands, and still ready"),
        Outcome::Cancelled => panic!("not cancelled"),
    }
    // A missing anim and a missing model keep their words.
    let missing = fields(&[("filename", "tbd\\ar_an94\\no_such_anim.xanim_bin"), ("model", SKELETON)]);
    let Outcome::Failed(f1) = load::load_anim(&fx.pd, &AnimRequest { anim_file: "tbd\\ar_an94\\no_such_anim.xanim_bin", ..request(&missing, &choice, false) }, &no_cancel()) else {
        panic!("a missing anim file fails")
    };
    assert_eq!(f1.error, "Animation file not found: tbd\\ar_an94\\no_such_anim.xanim_bin");
    let nothing = fields(&[("filename", ANIM_FILE)]);
    let Outcome::Failed(f2) = load::load_anim(&fx.pd, &request(&nothing, &choice, false), &no_cancel()) else { panic!("no model fails") };
    assert_eq!(f2.error, "Set previewModel (or model) to preview this animation.");
    let nowhere = fields(&[("filename", ANIM_FILE), ("model", "tbd\\an94\\no_such_model.xmodel_bin")]);
    let Outcome::Failed(f3) = load::load_anim(&fx.pd, &request(&nowhere, &choice, false), &no_cancel()) else { panic!("a missing model fails") };
    assert_eq!(f3.error, "Model file not found: tbd\\an94\\no_such_model.xmodel_bin");
    let blank = fields(&[("filename", ""), ("model", SKELETON)]);
    let Outcome::Failed(f4) = load::load_anim(&fx.pd, &AnimRequest { anim_file: "", ..request(&blank, &choice, false) }, &no_cancel()) else { panic!("no file fails") };
    assert_eq!(f4.error, "No animation filename set.");
}

#[test]
fn ap_prev_19_a_model_file_that_is_there_but_cannot_be_read_says_could_not_parse() {
    // The message itself (a real unreadable file is not at hand): the name only, never the path.
    assert_eq!(load::parse_failure(Path::new("C:\\bo3\\model_export\\w\\gun.xmodel_bin")), "Could not parse gun.xmodel_bin.");
    assert_eq!(load::skeleton_only("rig.xmodel_bin"), "rig.xmodel_bin is a skeleton without geometry: set previewModel to see the animation on viewhands.");
}

#[test]
fn ap_prev_23_the_viewhands_and_gun_come_in_the_order_the_anim_the_user_and_the_weapon_give() {
    let Some(fx) = open() else { return };
    if fx.pd.data.gdt.find_typed(GUN, "xmodel").is_none() {
        eprintln!("the GDTs do not hold {GUN}; skipped");
        return;
    }
    let raw = raw_path(&fx);
    let cancel = no_cancel();
    // Gun order: the chosen gun, then previewAttachModel, then the playing weapon's gunModel.
    let chosen_gun = ViewmodelChoice { gun: Some(GUN.into()), ..ViewmodelChoice::default() };
    let scene = compose::prepare_viewmodel(&fx.pd, ANIM, &an94(&[]), &chosen_gun, raw.as_deref(), None, &cancel).expect("scene");
    assert!(scene.description.contains(&format!("gun {GUN} (chosen)")), "{}", scene.description);
    let none = ViewmodelChoice { gun: Some("none".into()), ..ViewmodelChoice::default() };
    let scene = compose::prepare_viewmodel(&fx.pd, ANIM, &an94(&[("previewAttachModel", GUN)]), &none, raw.as_deref(), None, &cancel).expect("scene");
    assert!(!scene.description.contains("gun "), "none draws no gun: {}", scene.description);
    let attach = ViewmodelChoice::default();
    let scene = compose::prepare_viewmodel(&fx.pd, ANIM, &an94(&[("previewAttachModel", GUN)]), &attach, raw.as_deref(), None, &cancel).expect("scene");
    assert!(scene.description.contains(&format!("gun {GUN} (previewAttachModel)")), "{}", scene.description);
    assert!(!scene.attached.is_empty());
    // Hands: a previewModel is used as it is; a chosen name that is no xmodel counts as nothing.
    let hands = "c_zom_zod_boxer_viewhands";
    if fx.pd.data.gdt.find_typed(hands, "xmodel").is_some() {
        let scene = compose::prepare_viewmodel(&fx.pd, ANIM, &an94(&[("previewModel", hands)]), &none, raw.as_deref(), None, &cancel).expect("scene");
        assert_eq!(scene.hands.as_deref(), Some(hands));
        assert_eq!(scene.hands_via, None, "the anim's own previewModel needs no via");
        let user = ViewmodelChoice { hands: Some(hands.into()), gun: Some("none".into()), last_hands: None, ..ViewmodelChoice::default() };
        let scene = compose::prepare_viewmodel(&fx.pd, ANIM, &an94(&[]), &user, raw.as_deref(), None, &cancel).expect("scene");
        assert_eq!(scene.hands.as_deref(), Some(hands));
        assert_eq!(scene.hands_via.as_deref(), Some("chosen"), "the user's choice has no tolerance to meet");
        // The session's last hands are the last resort, and only within the tolerance.
        let last = ViewmodelChoice { hands: None, gun: Some("none".into()), last_hands: Some(hands.into()), ..ViewmodelChoice::default() };
        if let Ok(scene) = compose::prepare_viewmodel(&fx.pd, ANIM, &an94(&[]), &last, raw.as_deref(), None, &cancel) {
            if scene.hands.as_deref() == Some(hands) {
                assert_eq!(scene.hands_via.as_deref(), Some("last chosen"));
            } else {
                assert!(scene.description.contains("skipped") || scene.hands.is_none() || scene.hands_via.as_deref() != Some("last chosen"));
            }
        }
    }
    let bogus = ViewmodelChoice { hands: Some("not_an_xmodel_zz".into()), gun: Some("none".into()), last_hands: None, ..ViewmodelChoice::default() };
    if let Ok(scene) = compose::prepare_viewmodel(&fx.pd, ANIM, &an94(&[]), &bogus, raw.as_deref(), None, &cancel) {
        assert_ne!(scene.hands_via.as_deref(), Some("chosen"), "a name that is no xmodel is drawn as if the box were empty");
    }
}
