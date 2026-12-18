//! AP-SHOTS-61, the schema half: the `xmodel-schema` group of Apex.Shots over the mock xmodel schema (the shape the
//! LOD editor and the preview read). The Dragon half is the component registry tests in `ap-files` and the cache
//! locator tests in `ap-render-data`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

use std::collections::HashSet;

use ap_gdf::mock::mock_schemas;
use ap_gdf::{PropertyDef, PropertyKind};

fn xmodel() -> Vec<PropertyDef> {
    mock_schemas().get("xmodel").unwrap().properties.clone()
}

fn p<'a>(props: &'a [PropertyDef], key: &str) -> Option<&'a PropertyDef> {
    props.iter().find(|d| d.key == key)
}

const FILES: [&str; 7] = ["mediumLod", "lowLod", "lowestLod", "lod4File", "lod5File", "lod6File", "lod7File"];
const RIGID: [&str; 7] = [
    "forceMediumLodRigid",
    "forceLowLodRigid",
    "forceLowestLodRigid",
    "forceLod4Rigid",
    "forceLod5Rigid",
    "forceLod6Rigid",
    "forceLod7Rigid",
];
const AUTO: [&str; 7] = [
    "autogenMediumLod",
    "autogenLowLod",
    "autogenLowestLod",
    "autogenLod4",
    "autogenLod5",
    "autogenLod6",
    "autogenLod7",
];

#[test]
fn ap_shots_61_keys_are_unique_and_the_old_lod_keys_are_gone() {
    let props = xmodel();
    let keys: HashSet<&str> = props.iter().map(|d| d.key.as_str()).collect();
    assert_eq!(keys.len(), props.len());
    for old in ["lodMedium", "lodLow", "lodBias", "bulletCollisionLOD"] {
        assert!(p(&props, old).is_none(), "{old}");
    }
}

#[test]
fn ap_shots_61_seven_lod_slots_have_a_file_a_force_rigid_and_an_autogen_with_a_percent() {
    let props = xmodel();
    assert!(p(&props, "filename").is_some());
    assert!(FILES.iter().all(|k| p(&props, k).is_some_and(|d| d.kind == PropertyKind::Text)));
    assert!(RIGID.iter().chain(&AUTO).all(|k| p(&props, k).is_some_and(|d| d.kind == PropertyKind::Toggle)));
    for k in AUTO {
        let d = p(&props, &format!("{k}Percent")).unwrap_or_else(|| panic!("{k}Percent"));
        assert!(d.kind == PropertyKind::Number && d.min == 0.0 && d.max == 100.0, "{k}Percent");
    }
    assert_eq!(p(&props, "customAutogenParams").unwrap().kind, PropertyKind::Toggle);
}

#[test]
fn ap_shots_61_defaults_are_the_deffiles() {
    let props = xmodel();
    let d = |k: &str| p(&props, k).unwrap_or_else(|| panic!("{k}")).default.clone();
    assert_eq!(
        (d("lodPositionPriority"), d("lodNormalPriority"), d("LodUvPriority"), d("LodColorPriority")),
        ("12".into(), "1.54".into(), "3.5".into(), "0.008".into())
    );
    assert_eq!((d("autogenMediumLodPercent"), d("autogenLowLodPercent")), ("50".into(), "25".into()));
    for k in [
        "autogenLowestLodPercent",
        "autogenLod4Percent",
        "autogenLod5Percent",
        "autogenLod6Percent",
        "autogenLod7Percent",
    ] {
        assert_eq!(d(k), "13", "{k}");
    }
    assert_eq!((d("dropLOD"), d("ShadowLOD")), ("Auto".into(), "Auto".into()));
}

#[test]
fn ap_shots_61_bias_keys_and_the_drop_shadow_and_bullet_collision_choices() {
    let props = xmodel();
    for k in ["LODBiasPercent", "LODBiasOffsetCP", "LODBiasOffsetMP"] {
        assert_eq!(p(&props, k).unwrap().kind, PropertyKind::Number, "{k}");
    }
    for k in ["dropLOD", "ShadowLOD"] {
        let d = p(&props, k).unwrap();
        assert_eq!(d.kind, PropertyKind::Choice);
        for c in ["Medium", "Low", "Lowest", "LOD4", "LOD5", "LOD6", "LOD7"] {
            assert!(d.choices.iter().any(|x| x == c), "{k} lacks {c}");
        }
    }
    let b = p(&props, "BulletCollisionLOD").unwrap();
    assert_eq!(b.kind, PropertyKind::Choice);
    for c in ["None", "High", "Lowest", "LOD7", "Custom"] {
        assert!(b.choices.iter().any(|x| x == c), "BulletCollisionLOD lacks {c}");
    }
}
