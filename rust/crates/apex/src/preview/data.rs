//! The install's preview data, loaded once for every preview (C# `ToolsGfxPreviewService`, AP-PREV-43): the GDT
//! overlay of unsaved edits, the shader and image caches, the lighting states. Loaded off the UI thread the first time
//! a preview asks; a load that can't be drawn says why.

use std::path::PathBuf;
use std::sync::Arc;

use ap_gdt::edits::fold_key;
use ap_model::store::AssetStore;
use ap_render::data::{DataOptions, InstallPaths, RenderData};
use ap_render::environment::Environment;
use ap_render::preview::compose::PreviewData;
use ap_render::preview::lookup::OverlayLookup;
use ap_render::preview::reuse::PreparedCache;
use ap_render::preview::weapons::WeaponLookup;
use ap_render_data::assets::gdt::GdtEntry;
use ap_render_data::lighting::PreviewLightState;

/// Everything a preview draws with.
#[derive(Clone)]
pub struct Ready {
    pub pd: PreviewData,
    pub env: Arc<Environment>,
}

/// The data, or why the renderer can't be used.
pub type Loaded = Result<Ready, String>;

/// Why the ToolsGfx renderer isn't tried at all (before any IO), or `None`.
pub fn forced_off() -> Option<String> {
    std::env::var("APEX_PREVIEW_RENDERER")
        .ok()
        .filter(|v| v.eq_ignore_ascii_case("gl"))
        .map(|_| "OpenGL forced (APEX_PREVIEW_RENDERER=gl)".to_owned())
}

/// Loads the data for the install at `root` (blocking: a background task). `host_error` is the viewport host's own
/// failure (no device, no composition), which makes the renderer unavailable for the whole process.
pub fn load(root: Option<PathBuf>, host_error: Option<String>, light: PreviewLightState) -> Loaded {
    if let Some(reason) = forced_off() {
        return Err(reason);
    }
    if let Some(e) = host_error {
        return Err(format!("D3D11 interop unavailable: {e}"));
    }
    let Some(root) = root else { return Err("BO3 install not available".into()) };
    if !InstallPaths::new(&root).is_available() {
        return Err("ToolsGfx shader cache / techsetdefs not found under share\\".into());
    }
    let lookup = OverlayLookup::for_install(&root);
    let data = RenderData::open(&root, DataOptions { lookup: Some(Box::new(lookup.clone())), ..DataOptions::default() }).map_err(|e| format!("{e:#}"))?;
    let data = Arc::new(data);
    let env = Environment::load(data.clone()).map_err(|e| format!("preview lighting unavailable: {e:#}"))?;
    // The default state's skybox, so the first frame has it.
    let _ = env.sky(light);
    Ok(Ready {
        pd: PreviewData { data, lookup, cache: Arc::new(PreparedCache::default()), weapons: Arc::new(WeaponLookup::default()) },
        env: Arc::new(env),
    })
}

/// The overlay's entries: every asset the session changed or made, and the ones derived from them (their merged
/// values must see the change), with their own values.
pub fn overlay_entries(store: &AssetStore) -> Vec<GdtEntry> {
    let mut ids: Vec<_> = store.records().filter(|(_, r)| r.is_live() && (r.has_session_edits() || r.is_new())).map(|(id, _)| id).collect();
    ids.extend(store.changed_records());
    let mut i = 0;
    while i < ids.len() {
        let name = store.record(ids[i]).name().to_owned();
        for d in store.derivers_of(&name) {
            if !ids.contains(d) {
                ids.push(*d);
            }
        }
        i += 1;
    }
    let mut seen = std::collections::HashSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(*id))
        .filter(|id| store.record(*id).is_live())
        .map(|id| {
            let rec = store.record(id);
            GdtEntry {
                name: rec.name().to_owned(),
                gdf: rec.parent().is_none().then(|| format!("{}.gdf", rec.type_name())),
                parent: rec.parent().map(str::to_owned),
                fields: store.values(id).iter().map(|(k, v)| (k.to_owned(), v.clone())).collect(),
                source_file: store.gdt(rec.gdt()).file_name().to_owned(),
            }
        })
        .collect()
}

/// A preview's dependency on an asset's values: the keys it reads, folded, with their values.
pub fn snapshot(store: &AssetStore, id: ap_model::record::RecordId, keep: impl Fn(&str) -> bool) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> =
        store.effective_values(id).iter().filter(|(k, _)| keep(k)).map(|(k, v)| (fold_key(k).into_owned(), v.clone())).collect();
    out.sort();
    out
}
