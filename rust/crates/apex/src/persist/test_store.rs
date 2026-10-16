//! A small store over GDTs held in memory, for the persistence tests.

use std::sync::Arc;

use ap_gdt::encoding::GdtEncoding;
use ap_gdt::index::index;
use ap_gdt::stamp::Stamp;
use ap_model::store::{AssetStore, GdtLoad, MemorySource};

pub const A: &[u8] = b"{\r\n\t\"gun\" ( \"bulletweapon.gdf\" )\r\n\t{\r\n\t\t\"damage\" \"40\"\r\n\t\t\"name\" \"Gun\"\r\n\t}\r\n\t\"gun_up\" ( \"gun\" )\r\n\t{\r\n\t\t\"damage\" \"50\"\r\n\t}\r\n}\r\n";
pub const B: &[u8] = b"{\r\n\t\"nade\" ( \"grenadeweapon.gdf\" )\r\n\t{\r\n\t\t\"fuse\" \"3\"\r\n\t}\r\n}\r\n";

/// `source_data/a.gdt` (gun, gun_up derived from it) and `source_data/b.gdt` (nade), with `a` as given.
pub fn store_with(a: &[u8]) -> AssetStore {
    let enc = GdtEncoding::for_code_page(1252);
    let mut source = MemorySource::new();
    source.insert(r"C:\bo3\source_data\a.gdt", a.to_vec());
    source.insert(r"C:\bo3\source_data\b.gdt", B);
    let mut store = AssetStore::new(Arc::new(source), enc);
    store.add_gdts(vec![
        GdtLoad {
            name: "source_data/a.gdt".into(),
            path: Some(r"C:\bo3\source_data\a.gdt".into()),
            stamp: Some(Stamp::of(a)),
            assets: index(a, enc),
            sidecar: None,
        },
        GdtLoad {
            name: "source_data/b.gdt".into(),
            path: Some(r"C:\bo3\source_data\b.gdt".into()),
            stamp: Some(Stamp::of(B)),
            assets: index(B, enc),
            sidecar: None,
        },
    ]);
    store
}

pub fn store() -> AssetStore {
    store_with(A)
}
