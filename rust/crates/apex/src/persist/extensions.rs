//! The extensions' banners once the catalog is in (C# `MainViewModel.ReportExtensions`; AP-EXT-03, AP-EXT-17,
//! AP-SAVE-17): a neutral notice for each problem there is, never one banner for several unrelated ones. One per
//! extension Apex left parts of out, one for `.gdtx` files put back after a save that was removing them didn't
//! finish, and one for extension data whose asset isn't in its GDT any more. Nothing is changed or removed; each
//! tooltip lists the detail. The words are `ap_ext::registry`'s.

use ap_ext::Registry;
use ap_ext::registry::{Notice, orphan_notice, recovered_notice, startup_notices};
use ap_model::store::AssetStore;
use titanium::prelude::*;

use super::Persist;

/// The notices for what loading `store` and `registry` found, in the order the C# says them.
pub fn extension_notices(store: &AssetStore, registry: &Registry) -> Vec<Notice> {
    let mut notices = startup_notices(&registry.diagnostics());
    let mut recovered: Vec<(String, String)> = Vec::new();
    let mut orphans: Vec<(String, String, String)> = Vec::new();
    for (id, gdt) in store.gdts() {
        let Some(sidecar) = gdt.sidecar() else { continue };
        let file = gdt.file_name().to_owned();
        if sidecar.recovered {
            let shown = sidecar.path().map_or_else(|| gdt.name().to_owned(), |p| p.display().to_string());
            recovered.push((file.clone(), shown));
        }
        for block in sidecar.orphans(|name| store.find_in_gdt(id, name).is_some()) {
            orphans.push((file.clone(), block.asset().to_owned(), block.extension().to_owned()));
        }
    }
    notices.extend(recovered_notice(&recovered));
    notices.extend(orphan_notice(&orphans));
    notices
}

impl Persist {
    /// Raises the startup banners for the loaded extensions and `.gdtx` files.
    pub(super) fn report_extensions(&mut self, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        let notices = {
            let d = document.read(cx);
            extension_notices(&d.store, &d.extensions)
        };
        for n in notices {
            self.alert(n.text, n.detail.unwrap_or_default(), false, None, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ap_gdt::encoding::GdtEncoding;
    use ap_gdt::index::index;
    use ap_gdt::stamp::Stamp;
    use ap_model::store::{GdtLoad, MemorySource, SidecarLoad};

    use super::*;

    const GDT: &[u8] = b"{\r\n\t\"gun\" ( \"bulletweapon.gdf\" )\r\n\t{\r\n\t\t\"damage\" \"40\"\r\n\t}\r\n}\r\n";
    const GDTX: &[u8] =
        b"{\r\n\t\"gun\" ( \"weapon-tech.gdf\" )\r\n\t{\r\n\t\t\"k\" \"1\"\r\n\t}\r\n\t\"ghost\" ( \"weapon-tech.gdf\" )\r\n\t{\r\n\t\t\"k\" \"2\"\r\n\t}\r\n}\r\n";

    fn store(recovered: bool) -> AssetStore {
        let enc = GdtEncoding::for_code_page(1252);
        let mut source = MemorySource::new();
        source.insert("C:/bo3/source_data/a.gdt", GDT);
        source.insert("C:/bo3/source_data/a.gdtx", GDTX);
        let mut store = AssetStore::new(Arc::new(source), enc);
        store.add_gdts(vec![GdtLoad {
            name: "source_data/a.gdt".into(),
            path: Some("C:/bo3/source_data/a.gdt".into()),
            stamp: Some(Stamp::of(GDT)),
            assets: index(GDT, enc),
            sidecar: Some(SidecarLoad {
                path: "C:/bo3/source_data/a.gdtx".into(),
                stamp: Some(Stamp::of(GDTX)),
                assets: index(GDTX, enc),
                recovered,
            }),
        }]);
        store
    }

    #[test]
    fn ap_ext_17_an_extension_block_with_no_asset_is_one_notice_and_is_kept() {
        let notices = extension_notices(&store(false), &Registry::default());
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].text.starts_with("a.gdtx has "), "{}", notices[0].text);
        assert!(notices[0].text.contains("data for ghost, which isn't in a.gdt"), "{}", notices[0].text);
        assert!(notices[0].detail.as_deref().is_some_and(|d| d.contains("a.gdtx: ghost")));
    }

    #[test]
    fn ap_save_17_a_put_back_gdtx_says_so_before_the_orphans() {
        let notices = extension_notices(&store(true), &Registry::default());
        assert_eq!(notices.len(), 2);
        assert!(notices[0].text.starts_with("Apex put back a.gdtx: a save that was removing it didn't finish."));
        assert!(notices[0].detail.as_deref().is_some_and(|d| d.contains("a.gdtx")));
        assert!(notices[1].text.contains("ghost"));
    }

    #[test]
    fn ap_ext_03_nothing_to_say_is_no_notice() {
        let enc = GdtEncoding::for_code_page(1252);
        let mut plain = AssetStore::new(Arc::new(MemorySource::new()), enc);
        plain.add_gdts(vec![GdtLoad {
            name: "source_data/a.gdt".into(),
            path: Some("C:/bo3/source_data/a.gdt".into()),
            stamp: Some(Stamp::of(GDT)),
            assets: index(GDT, enc),
            sidecar: None,
        }]);
        assert!(extension_notices(&plain, &Registry::default()).is_empty());
    }
}
