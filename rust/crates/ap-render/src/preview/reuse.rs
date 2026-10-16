//! Prepared models reused while nothing they were built from changed (C# `ToolsGfxPreviewService.Reuse`, AP-PREV-50):
//! up to six, most recently used first, keyed by (key, options). One is handed back — the very same instance, so the
//! device keeps its GPU copy — when every GDT record it looked up is still current and the files it was read from (its
//! LOD exports, its images' sources, and any the caller names) have the times they had.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use anyhow::Result;
use ap_render_data::assets::gdt::{GdtEntry, GdtLookup};
use ap_render_data::conversion::{CacheOrigin, ConversionEvent};

use super::lookup::{Dependency, OverlayLookup};
use crate::assets::{ModelOptions, PreparedModel};
use crate::data::RenderData;

/// How many prepared models are kept.
pub const PREPARED_CAPACITY: usize = 6;

/// xmodel fields naming the export files its LODs are read from.
const LOD_FIELDS: [&str; 8] = ["filename", "mediumLod", "lowLod", "lowestLod", "lod4File", "lod5File", "lod6File", "lod7File"];

/// A prepared model and, when part of it came from Apex's converter, the status line's note ("converted by Apex (…)").
#[derive(Clone)]
pub struct Prepared {
    pub model: Arc<PreparedModel>,
    pub conversion_note: Option<String>,
}

struct Entry {
    key: String,
    options: ModelOptions,
    prepared: Prepared,
    dependencies: Vec<Dependency>,
    files: Vec<(PathBuf, Option<SystemTime>)>,
}

/// The cache (one per install's data).
#[derive(Default)]
pub struct PreparedCache {
    entries: Mutex<VecDeque<Entry>>,
}

fn mtime(path: &PathBuf) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl PreparedCache {
    /// `prepare`'s model, or the one it made before for `key` and `options` while nothing it was built from changed.
    /// Call on a worker thread.
    pub fn reuse(
        &self,
        data: &RenderData,
        lookup: &OverlayLookup,
        key: &str,
        options: &ModelOptions,
        files: &[PathBuf],
        prepare: impl FnOnce() -> Result<PreparedModel>,
    ) -> Result<Prepared> {
        let hit = {
            let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            entries
                .iter()
                .find(|e| e.key.eq_ignore_ascii_case(key) && e.options == *options)
                .map(|e| (e.prepared.clone(), e.dependencies.clone(), e.files.clone()))
        };
        if let Some((prepared, deps, files)) = hit
            && lookup.is_current(&deps)
            && files.iter().all(|(p, t)| mtime(p) == *t)
        {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(i) = entries.iter().position(|e| Arc::ptr_eq(&e.prepared.model, &prepared.model))
                && let Some(e) = entries.remove(i)
            {
                entries.push_front(e);
            }
            return Ok(prepared);
        }
        let log = data.models.backend().log();
        let before = log.events().len();
        let recorder = lookup.record();
        let model = prepare()?;
        let dependencies = recorder.dependencies();
        drop(recorder);
        let events = log.events();
        let conversion_note = conversion_summary(events.get(before..).unwrap_or_default());
        let mut paths: Vec<PathBuf> = files.to_vec();
        for (name, _) in &dependencies {
            if let Some(e) = data.gdt.find(name) {
                paths.extend(source_files(data, &e));
            }
        }
        paths.sort();
        paths.dedup();
        let files = paths.into_iter().map(|p| {
            let t = mtime(&p);
            (p, t)
        });
        let prepared = Prepared { model: Arc::new(model), conversion_note };
        let entry = Entry { key: key.to_owned(), options: options.clone(), prepared: prepared.clone(), dependencies, files: files.collect() };
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.retain(|e| !(e.key.eq_ignore_ascii_case(key) && e.options == *options));
        entries.push_front(entry);
        entries.truncate(PREPARED_CAPACITY);
        Ok(prepared)
    }

    /// Forgets the prepared models of `key` (new caches appeared that its sources don't show).
    pub fn forget(&self, key: &str) {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).retain(|e| !e.key.eq_ignore_ascii_case(key));
    }

    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The files an entry's model is read from: an xmodel's LOD exports, an image's source.
fn source_files(data: &RenderData, e: &GdtEntry) -> Vec<PathBuf> {
    let Some(gdf) = &e.gdf else { return Vec::new() };
    if GdtEntry::is_type(gdf, "xmodel") {
        return LOD_FIELDS
            .iter()
            .filter_map(|f| e.fields.get(*f))
            .filter(|v| !v.trim().is_empty())
            .map(|v| data.models.resolve_model_export_path(v))
            .collect();
    }
    if GdtEntry::is_type(gdf, "image")
        && let Some(base) = e.fields.get("baseImage").filter(|v| !v.is_empty())
        && let Some(source) = data.resolve_source_path(base.split(',').next().unwrap_or_default())
    {
        return vec![source];
    }
    Vec::new()
}

/// "converted by Apex (3 files, 120 ms)" or "converted by Apex (cached, 2 files)" for the events of one preparation,
/// `None` when nothing came from Apex (C# `ConversionScope.Summary`).
pub fn conversion_summary(events: &[ConversionEvent]) -> Option<String> {
    let ok: Vec<&ConversionEvent> = events.iter().filter(|e| e.error.is_none()).collect();
    if ok.is_empty() {
        return None;
    }
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    let converted: Vec<&&ConversionEvent> = ok.iter().filter(|e| e.origin == CacheOrigin::ApexConverted).collect();
    if !converted.is_empty() {
        let ms: f64 = converted.iter().map(|e| e.milliseconds).sum();
        return Some(format!("converted by Apex ({} file{}, {ms:.0} ms)", converted.len(), plural(converted.len())));
    }
    Some(format!("converted by Apex (cached, {} file{})", ok.len(), plural(ok.len())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(origin: CacheOrigin, ms: f64, error: Option<&str>) -> ConversionEvent {
        ConversionEvent { asset: "a".into(), path: PathBuf::from("a"), origin, milliseconds: ms, error: error.map(Into::into) }
    }

    #[test]
    fn ap_prev_18_the_conversion_note_counts_this_preparation_only() {
        assert_eq!(conversion_summary(&[]), None);
        assert_eq!(conversion_summary(&[event(CacheOrigin::ApexConverted, 1.0, Some("bad"))]), None);
        assert_eq!(
            conversion_summary(&[event(CacheOrigin::ApexConverted, 100.4, None), event(CacheOrigin::ApexConverted, 20.0, None)]).as_deref(),
            Some("converted by Apex (2 files, 120 ms)")
        );
        assert_eq!(conversion_summary(&[event(CacheOrigin::ApexCache, 0.0, None)]).as_deref(), Some("converted by Apex (cached, 1 file)"));
    }
}
