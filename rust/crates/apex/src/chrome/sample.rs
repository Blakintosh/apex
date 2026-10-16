//! Sample data (AP-BOOT-07): a small generated set of assets held in memory, for looking around without a Black Ops III
//! install. Weapons that derive from each other, and the images, materials and models they point at. Nothing is read
//! from or written to disk; Save says so (AP-SAVE-03).

use std::sync::Arc;

use ap_gdf::{AssetSchema, PropertyDef, PropertyKind};
use ap_gdt::encoding::GdtEncoding;
use ap_gdt::index::index;
use ap_gdt::stamp::Stamp;
use ap_model::store::{AssetStore, GdtLoad, MemorySource};

/// Set to `1`, Apex starts on sample data (`--mock` does the same).
pub const VARIABLE: &str = "APEX_FORCE_MOCK";

/// Whether this start was asked to use sample data: `APEX_FORCE_MOCK=1` or `--mock` (any case).
pub fn requested() -> bool {
    std::env::var(VARIABLE).is_ok_and(|v| v == "1") || std::env::args().skip(1).any(|a| a.eq_ignore_ascii_case("--mock"))
}

fn block(head: &str, props: &[(&str, String)]) -> String {
    let mut s = format!("{head}\t{{\r\n");
    for (k, v) in props {
        s.push_str(&format!("\t\t\"{k}\" \"{v}\"\r\n"));
    }
    s.push_str("\t}\r\n");
    s
}

fn root(name: &str, gdf: &str, props: &[(&str, String)]) -> String {
    block(&format!("\t\"{name}\" ( \"{gdf}.gdf\" )\r\n"), props)
}

fn derived(name: &str, parent: &str, props: &[(&str, String)]) -> String {
    block(&format!("\t\"{name}\" [ \"{parent}\" ]\r\n"), props)
}

fn text(v: &str) -> String {
    v.to_owned()
}

/// The weapons file: five weapons and an upgraded version of each.
fn weapons() -> String {
    let mut out = String::new();
    let guns = [
        ("ar_sample", "Full Auto", 40, 30),
        ("smg_sample", "Full Auto", 28, 40),
        ("lmg_sample", "Full Auto", 34, 100),
        ("pistol_sample", "Single Shot", 55, 12),
        ("sniper_sample", "Single Shot", 150, 5),
    ];
    for (i, (name, fire, damage, clip)) in guns.iter().enumerate() {
        let weapon = format!("wpn_{name}");
        out.push_str(&root(
            &weapon,
            "bulletweapon",
            &[
                ("displayName", format!("Sample {name}")),
                ("fireType", text(fire)),
                ("damage", damage.to_string()),
                ("clipSize", clip.to_string()),
                ("auto", text(if *fire == "Full Auto" { "1" } else { "0" })),
                ("viewModel", format!("c_sample_{name}_view")),
                ("reloadTime", format!("{}.{}", 1 + i % 3, 5 + i)),
            ],
        ));
        out.push_str(&derived(&format!("{weapon}_upgraded"), &weapon, &[("damage", (damage * 2).to_string()), ("clipSize", (clip * 3 / 2).to_string())]));
    }
    format!("{{\r\n{out}}}\r\n")
}

/// The environment file: images, the materials that use them and the models that use those.
fn environment() -> String {
    let mut out = String::new();
    for (i, subject) in ["brick", "plaster", "wood_planks", "concrete", "sandbag", "rust"].iter().enumerate() {
        for (suffix, semantic) in [("c", "diffuseMap"), ("n", "normalMap")] {
            out.push_str(&root(
                &format!("i_{subject}_01_{suffix}"),
                "image",
                &[
                    ("baseImage", format!("texture_assets/env/{subject}_01_{suffix}.tif")),
                    ("semantic", text(semantic)),
                    ("compression", text(if suffix == "n" { "normal" } else { "compressed" })),
                ],
            ));
        }
        out.push_str(&root(
            &format!("mtl_{subject}_01"),
            "material",
            &[("colorMap", format!("i_{subject}_01_c")), ("normalMap", format!("i_{subject}_01_n"))],
        ));
        out.push_str(&root(
            &format!("p7_{subject}_wall_{:02}", i + 1),
            "xmodel",
            &[("filename", format!("env/{subject}/wall_{:02}.xmodel_bin", i + 1)), ("material", format!("mtl_{subject}_01"))],
        ));
    }
    format!("{{\r\n{out}}}\r\n")
}

fn prop(key: &str, label: &str, category: &str, kind: PropertyKind, default: &str) -> PropertyDef {
    let mut p = PropertyDef::new(key, label, category, kind, "");
    p.default = default.to_owned();
    p
}

/// A deffile for each type the sample holds.
pub fn schemas() -> Vec<Arc<AssetSchema>> {
    let mut fire = prop("fireType", "Fire type", "Firing", PropertyKind::Choice, "Full Auto");
    fire.choices = vec!["Full Auto".into(), "Single Shot".into(), "Burst".into()];
    let mut compression = prop("compression", "Compression", "Image", PropertyKind::Choice, "compressed");
    compression.choices = vec!["compressed".into(), "normal".into(), "uncompressed".into()];
    let schema = |type_name: &str, props: Vec<PropertyDef>| Arc::new(AssetSchema::new(type_name, &format!("{type_name}.gdf"), props));
    vec![
        schema(
            "bulletweapon",
            vec![
                prop("displayName", "Display name", "General", PropertyKind::Text, ""),
                fire,
                prop("damage", "Damage", "Firing", PropertyKind::Number, "10"),
                prop("clipSize", "Clip size", "Ammo", PropertyKind::Number, "5"),
                prop("reloadTime", "Reload time", "Ammo", PropertyKind::Number, "2"),
                prop("auto", "Automatic", "Firing", PropertyKind::Toggle, "0"),
                prop("viewModel", "View model", "Models", PropertyKind::Text, ""),
            ],
        ),
        schema(
            "image",
            vec![
                prop("baseImage", "Base image", "Image", PropertyKind::Text, ""),
                prop("semantic", "Semantic", "Image", PropertyKind::Text, "diffuseMap"),
                compression,
            ],
        ),
        schema(
            "material",
            vec![prop("colorMap", "Colour map", "Maps", PropertyKind::Text, ""), prop("normalMap", "Normal map", "Maps", PropertyKind::Text, "")],
        ),
        schema(
            "xmodel",
            vec![prop("filename", "File name", "Model", PropertyKind::Text, ""), prop("material", "Material", "Model", PropertyKind::Text, "")],
        ),
    ]
}

/// The sample store: two GDTs held in memory, typed, with the deffiles above.
pub fn store(enc: GdtEncoding) -> AssetStore {
    let files = [("sample/source_data/sample_weapons.gdt", "source_data/sample_weapons.gdt", weapons()), ("sample/source_data/sample_env.gdt", "source_data/sample_env.gdt", environment())];
    let mut source = MemorySource::new();
    let mut loads = Vec::new();
    for (path, name, content) in files {
        let bytes = content.into_bytes();
        source.insert(path, bytes.clone());
        loads.push(GdtLoad { name: name.into(), path: Some(path.into()), stamp: Some(Stamp::of(&bytes)), assets: index(&bytes, enc), sidecar: None });
    }
    let mut store = AssetStore::new(Arc::new(source), enc);
    store.add_gdts(loads);
    store.resolve_types();
    for schema in schemas() {
        store.set_schema(schema);
    }
    store
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_boot_07_sample_data_has_typed_assets_that_reference_each_other() {
        let store = store(GdtEncoding::for_code_page(1252));
        assert_eq!(store.gdts().count(), 2);
        let upgraded = store.find("wpn_ar_sample_upgraded").expect("an upgraded weapon");
        assert_eq!(store.record(upgraded).type_name(), "bulletweapon");
        assert!(store.record(upgraded).parent().is_some());
        let model = store.find("p7_brick_wall_01").expect("a model");
        assert_eq!(store.record(model).type_name(), "xmodel");
        assert_eq!(store.records().count(), 34);
    }
}
