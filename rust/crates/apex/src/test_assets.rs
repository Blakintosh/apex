//! A store over GDTs (and `.gdtx` sidecars) held in memory, with a small weapon schema, for the table, compare and
//! record table tests.

#![allow(clippy::panic, reason = "test helpers")]

use std::sync::Arc;

use ap_gdf::{AssetSchema, PropertyDef, PropertyKind};
use ap_gdt::encoding::GdtEncoding;
use ap_gdt::index::index;
use ap_gdt::stamp::Stamp;
use ap_model::record::RecordId;
use ap_model::store::{AssetStore, GdtLoad, MemorySource, SidecarLoad};

pub const GDT: &str = r"C:\bo3\source_data\w.gdt";
pub const GDTX: &str = r"C:\bo3\source_data\w.gdtx";

pub fn enc() -> GdtEncoding {
    GdtEncoding::for_code_page(1252)
}

/// A root asset block of type `ty`.
pub fn root(name: &str, ty: &str, props: &[(&str, &str)]) -> String {
    block(&format!("\t\"{name}\" ( \"{ty}.gdf\" )\r\n"), props)
}

/// A derived asset block.
pub fn derived(name: &str, parent: &str, props: &[(&str, &str)]) -> String {
    block(&format!("\t\"{name}\" [ \"{parent}\" ]\r\n"), props)
}

/// An extension block in a `.gdtx`.
pub fn ext_block(asset: &str, ext: &str, props: &[(&str, &str)]) -> String {
    block(&format!("\t\"{asset}\" ( \"{ext}\" )\r\n"), props)
}

fn block(head: &str, props: &[(&str, &str)]) -> String {
    let mut s = format!("{head}\t{{\r\n");
    for (k, v) in props {
        s.push_str(&format!("\t\t\"{k}\" \"{v}\"\r\n"));
    }
    s.push_str("\t}\r\n");
    s
}

/// A store over one GDT holding `blocks` (and a sidecar holding `ext_blocks`, when any), with [`weapon_schema`].
pub fn store(blocks: &[String], ext_blocks: &[String]) -> AssetStore {
    let gdt = format!("{{\r\n{}}}\r\n", blocks.concat()).into_bytes();
    let mut source = MemorySource::new();
    source.insert(GDT, gdt.clone());
    let sidecar = (!ext_blocks.is_empty()).then(|| {
        let x = format!("{{\r\n{}}}\r\n", ext_blocks.concat()).into_bytes();
        source.insert(GDTX, x.clone());
        SidecarLoad { path: GDTX.into(), stamp: Some(Stamp::of(&x)), assets: index(&x, enc()), recovered: false }
    });
    let mut store = AssetStore::new(Arc::new(source), enc());
    store.add_gdts(vec![GdtLoad {
        name: "source_data/w.gdt".into(),
        path: Some(GDT.into()),
        stamp: Some(Stamp::of(&gdt)),
        assets: index(&gdt, enc()),
        sidecar,
    }]);
    store.resolve_types();
    store.set_schema(weapon_schema());
    store
}

pub fn prop(key: &str, label: &str, kind: PropertyKind, default: &str) -> PropertyDef {
    let mut p = PropertyDef::new(key, label, "General", kind, "");
    p.default = default.to_owned();
    p
}

/// `bulletweapon`: damage (number, 10), clipSize (number, 5), auto (toggle, 0), fireType (choice), viewModel (text).
pub fn weapon_schema() -> Arc<AssetSchema> {
    let mut fire = prop("fireType", "Fire type", PropertyKind::Choice, "Full Auto");
    fire.choices = vec!["Full Auto".into(), "Single Shot".into(), "Burst".into()];
    Arc::new(AssetSchema::new(
        "bulletweapon",
        "bulletweapon.gdf",
        vec![
            prop("damage", "Damage", PropertyKind::Number, "10"),
            prop("clipSize", "Clip size", PropertyKind::Number, "5"),
            prop("auto", "Auto", PropertyKind::Toggle, "0"),
            fire,
            prop("viewModel", "View model", PropertyKind::Text, ""),
        ],
    ))
}

pub fn id(store: &AssetStore, name: &str) -> RecordId {
    store.find(name).unwrap_or_else(|| panic!("no asset {name}"))
}

/// The ap-ext test fixture's extensions (weapon-tech: fields, the `wtKick#` table), merged with [`weapon_schema`].
pub fn weapon_extensions(store: &AssetStore) -> Arc<Vec<ap_ext::ExtensionSchema>> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ap-ext/tests/fixtures/manifests/main");
    let registry = ap_ext::Registry::load(&dir);
    let schema = store.schema("bulletweapon").cloned().unwrap_or_else(weapon_schema);
    registry.for_type(&schema)
}
