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
            runtime: Arc::new(GdfRuntime::new(None)),
            root: None,
            shipped: Arc::default(),
            nav: crate::nav::Nav::default(),
            bodies: None,
            extensions: Arc::default(),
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

    /// `id` as the search sees it.
    pub fn view(&self, id: RecordId) -> RecordView<'_> {
        RecordView { store: &self.store, id, problems: self.problems.contains(&id) }
    }

    /// Records whether `id` has problems now (the editor counts them as it checks the asset).
    pub fn set_problems(&mut self, id: RecordId, has: bool) -> bool {
        if has { self.problems.insert(id) } else { self.problems.remove(&id) }
    }
}
