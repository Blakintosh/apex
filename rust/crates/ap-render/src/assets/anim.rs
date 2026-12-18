//! An xanim's clip from the xanim cache, as APE plays it (C# `AnimPreviewSource.LoadClip`, AP-PREV-21 parity mode): the
//! cache converted against the GDT `model`, matched exactly when the sources are on disk, else APE's newest file by name.
//! The editor's composed viewmodel (AP-PREV-22) builds on this with a rig.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use ap_render_data::animation::{AnimClip, XAnimClip, XAnimType};
use ap_render_data::assets::gdt::GdtLookup;
use ap_render_data::assets::{CacheMatch, Lz4Files, ModelCacheLocator, XAnimData, XAnimQuery};

use crate::data::RenderData;

/// A clip and where it came from.
pub struct LoadedClip {
    pub clip: Arc<dyn AnimClip>,
    /// "xanim cache" when it matched the current sources, else "xanim cache, older than the export".
    pub origin: &'static str,
    pub file: String,
}

fn is_set(v: Option<&String>) -> bool {
    v.map(|s| s.trim()).is_some_and(|s| !s.is_empty() && s != "0")
}

/// The clip of xanim `name` from the xanim cache.
pub fn load_cached_clip(data: &RenderData, name: &str) -> Result<LoadedClip> {
    let entry = data.gdt.find_typed(name, "xanim").with_context(|| format!("xanim '{name}' not found in the GDTs"))?;
    clip_from_fields(data, name, &entry.fields)
}

/// [`load_cached_clip`] for fields already looked up.
pub fn clip_from_fields(data: &RenderData, name: &str, f: &HashMap<String, String>) -> Result<LoadedClip> {
    let type_text = f.get("type").map_or("relative", |s| s.as_str()).trim().to_owned();
    let kind = XAnimType::parse(Some(&type_text)).unwrap_or(XAnimType::Relative);
    let looping = is_set(f.get("looping"));
    let use_bones = is_set(f.get("useBones"));
    let node = f.get("node").cloned().unwrap_or_default();
    let anim_file = f.get("filename").map(|s| s.trim().to_owned()).unwrap_or_default();
    let model_file = f.get("model").map(|s| s.trim().to_owned()).unwrap_or_default();
    if model_file.is_empty() {
        anyhow::bail!("{name}: no model to find its xanim cache by");
    }
    let anim_bin = data.models.resolve_xanim_export_path(&anim_file);
    let model_bin = data.models.resolve_model_export_path(&model_file);
    let model_name = ModelCacheLocator::<ap_render_data::assets::ToolsGfxBackend>::xmodel_name(&model_bin);
    let query = XAnimQuery {
        anim_name: name,
        anim_bin: &anim_bin,
        type_: &type_text,
        looping,
        use_bones,
        node: &node,
        model_name: &model_name,
        model_bin: &model_bin,
    };
    let loc = data
        .models
        .find_xanim(name, &model_name, (!anim_file.is_empty()).then_some(&query))
        .with_context(|| format!("no xanim cache for {name}"))?;
    let xanim = match &loc.payload {
        Some(p) => XAnimData::parse(p, &loc.path.to_string_lossy())?,
        None => XAnimData::load(&loc.path, &Lz4Files)?,
    };
    let clip: Arc<dyn AnimClip> = Arc::new(XAnimClip::new(Arc::new(xanim), kind));
    let origin = if loc.match_kind == CacheMatch::Exact { "xanim cache" } else { "xanim cache, older than the export" };
    Ok(LoadedClip { clip, origin, file: loc.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() })
}
