//! The open install as one GPUI entity: the asset store, which assets have problems, and its revision. The Explorer,
//! the editor tabs and the inspector all read it; edits go through it so every view sees the same state.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use ap_gdf::GdfRuntime;
use ap_model::record::RecordId;
use ap_model::store::AssetStore;
use ap_model::view::RecordView;

pub struct Document {
    pub store: AssetStore,
    /// Assets with a validation problem (AP-PROP); the Explorer's `is:problems` and its dots read it.
    pub problems: HashSet<RecordId>,
    /// How many problems each of those assets has, and their sum: the status bar's "<n> problems" (AP-SHELL-09).
    pub problem_counts: std::collections::HashMap<RecordId, usize>,
    pub problem_total: usize,
    /// Each type's deffile, re-run per asset for what it shows, enables and offers (AP-EDT-12).
    pub runtime: Arc<GdfRuntime>,
    /// The Black Ops III folder file fields are relative to; `None` without an install.
    pub root: Option<PathBuf>,
    /// What the game ships: a reference to one is no missing asset (AP-PROP-67).
    pub shipped: Arc<ap_files::shipped::ShippedAssets>,
    /// Recents, pins, the last GDT used and what Copy set aside (AP-BRW-13, AP-BRW-47).
    pub nav: crate::nav::Nav,
    /// The store's body reader over the install's files: told when Apex writes or the watcher sees a file change.
    pub bodies: Option<Arc<ap_files::sources::DiskBodies>>,
    /// The installed schema extensions (AP-EXT): empty until the install has loaded, or when none are installed.
    pub extensions: Arc<ap_ext::Registry>,
    /// A save is running (or about to): placements and class changes wait for it, and so do their undo and redo
    /// (AP-BRW-43). Kept by `persist`.
    pub save_running: bool,
    // ── Stock (stock/): what each opened shipped asset has read about itself, by its record ──
    pub stock_origins: std::collections::HashMap<RecordId, ap_stock::StockOrigin>,
}

/// Where extensions are installed (AP-EXT-01): `APEX_EXTENSIONS_DIR`, else `extensions` in Apex's roaming data
/// folder (`APEX_DATA_DIR` or `APEX_SETTINGS_DIR` keep it out of the real `%AppData%\Apex`).
pub fn extensions_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(ap_ext::registry::DIR_VARIABLE).filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    ap_files::settings::DataEnv::from_system().folders().map(|f| f.roaming.join("extensions"))
}

impl Document {
    pub fn new(store: AssetStore) -> Self {
        Document {
            store,
            problems: HashSet::new(),
            problem_counts: std::collections::HashMap::new(),
            problem_total: 0,
            runtime: Arc::new(GdfRuntime::new(None)),
            root: None,
            shipped: Arc::default(),
            nav: crate::nav::Nav::default(),
            bodies: None,
            extensions: Arc::default(),
            save_running: false,
            stock_origins: std::collections::HashMap::new(),
        }
    }

    /// The extensions that add to `type_name`'s assets, merged with its deffile (empty without a schema).
    pub fn extension_schemas(&self, type_name: &str) -> Arc<Vec<ap_ext::ExtensionSchema>> {
        match self.store.schema(type_name) {
            Some(schema) => self.extensions.for_type(schema),
            None => Arc::default(),
        }
    }

    /// The extensions that add sections to the asset `id` shows. A shipped asset gets none: its sections would offer
    /// edits it cannot take (AP-LIB-08).
    pub fn extension_schemas_of(&self, id: RecordId) -> Arc<Vec<ap_ext::ExtensionSchema>> {
        if self.store.is_stock(id) {
            return Arc::default();
        }
        self.extension_schemas(self.store.record(id).type_name())
    }

    /// `id` as the search sees it.
    pub fn view(&self, id: RecordId) -> RecordView<'_> {
        RecordView { store: &self.store, id, problems: self.problems.contains(&id) }
    }

    /// Records how many problems `id` has now; true when the count changed. Problems are counted when an asset is
    /// opened and checked, never for the whole install up front (AP-BRW-27).
    pub fn set_problem_count(&mut self, id: RecordId, count: usize) -> bool {
        let before = if count == 0 { self.problem_counts.remove(&id) } else { self.problem_counts.insert(id, count) };
        let before = before.unwrap_or(0);
        self.problem_total = self.problem_total + count - before;
        if count > 0 {
            self.problems.insert(id);
        } else {
            self.problems.remove(&id);
        }
        before != count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_assets::{id, root, store};

    #[test]
    fn ap_lib_08_a_shipped_asset_has_no_extension_sections() {
        let s = store(&[root("gun", "bulletweapon", &[])], &[]);
        let mut doc = Document::new(s);
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ap-ext/tests/fixtures/manifests/main");
        doc.extensions = Arc::new(ap_ext::Registry::load(&dir));
        let local = id(&doc.store, "gun");
        assert!(!doc.extension_schemas_of(local).is_empty(), "a local weapon gets the weapon extension's sections");
        let shipped = doc.stock_record("weapon", "ar_standard", &[]);
        assert!(doc.store.is_stock(shipped));
        assert!(doc.extension_schemas_of(shipped).is_empty(), "a shipped weapon is read-only and shows none");
    }
}
