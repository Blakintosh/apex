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
    disk_version: u64,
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
        let disk_version = lookup.disk_version();
        let hit = {
            let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            entries
                .iter()
                .find(|e| e.key.eq_ignore_ascii_case(key) && e.options == *options)
                .map(|e| (e.prepared.clone(), e.disk_version, e.dependencies.clone(), e.files.clone()))
        };
        if let Some((prepared, entry_disk, deps, files)) = hit
            && entry_disk == disk_version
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
        let provisional_before = data.provisional_images_made();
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
        // The custom shader sources (with their includes) its materials were compiled from: an edit rebuilds it.
        paths.extend(shader_sources(&model));
        paths.sort();
        paths.dedup();
        let files = paths.into_iter().map(|p| {
            let t = mtime(&p);
            (p, t)
        });
        let prepared = Prepared { model: Arc::new(model), conversion_note };
        // Built with an image that is still being converted (shown uncompressed meanwhile): not kept, so the next
        // load of it is prepared again and takes the converted images from the cache.
        if data.provisional_images_made() != provisional_before {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            entries.retain(|e| !(e.key.eq_ignore_ascii_case(key) && e.options == *options));
            return Ok(prepared);
        }
        // Built before a disk invalidation finished: don't cache stale results over the newer disk state.
        if lookup.disk_version() != disk_version {
            return Ok(prepared);
        }
        let entry = Entry { key: key.to_owned(), options: options.clone(), prepared: prepared.clone(), disk_version, dependencies, files: files.collect() };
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

    /// Drops every cached prepared model (e.g. after GDTs changed on disk).
    pub fn clear(&self) {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }

    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The source files (full paths, includes too) of the custom shaders a model's materials were built with: none for the
/// install's core shaders.
pub fn shader_sources(model: &PreparedModel) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = model
        .materials
        .values()
        .flatten()
        .flat_map(|passes| passes.values())
        .flat_map(|pass| pass.stages.iter())
        .flat_map(|stage| stage.binary.sources.iter().cloned())
        .collect();
    paths.sort();
    paths.dedup();
    paths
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
    {
        let cut = base.split(',').next().unwrap_or_default();
        return match data.resolve_source_path(cut) {
            Some(source) => vec![source],
            // Keep missing candidate paths so adding the source file later busts the cached model.
            None => data.candidate_source_paths(cut),
        };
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

    use std::collections::{HashMap, HashSet};

    use crate::data::{DataOptions, RenderData};

    fn empty_model(name: &str) -> PreparedModel {
        PreparedModel {
            name: name.into(),
            options: ModelOptions::default(),
            lods: Vec::new(),
            overrides: HashMap::new(),
            materials: HashMap::new(),
            defaulted: HashSet::new(),
            warnings: Vec::new(),
        }
    }

    /// Data over an empty install folder: enough for the cache, which only asks which records a preparation read.
    struct Rig {
        data: RenderData,
        lookup: OverlayLookup,
        cache: PreparedCache,
        dir: tempfile::TempDir,
        _apex: tempfile::TempDir,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().expect("install folder");
        let apex = tempfile::tempdir().expect("apex cache");
        let data = RenderData::open(dir.path(), DataOptions { apex_cache_root: Some(apex.path().to_path_buf()), ..DataOptions::default() }).expect("data");
        Rig { lookup: OverlayLookup::for_install(dir.path()), data, cache: PreparedCache::default(), dir, _apex: apex }
    }

    impl Rig {
        fn get(&self, key: &str, options: &ModelOptions, files: &[PathBuf], made: &std::cell::Cell<usize>) -> Prepared {
            self.cache
                .reuse(&self.data, &self.lookup, key, options, files, || {
                    made.set(made.get() + 1);
                    Ok(empty_model(key))
                })
                .expect("prepared")
        }
    }

    #[test]
    fn ap_prev_50_the_same_key_and_options_hand_back_the_same_instance() {
        let rig = rig();
        let made = std::cell::Cell::new(0);
        let a = rig.get("k", &ModelOptions::default(), &[], &made);
        let b = rig.get("K", &ModelOptions::default(), &[], &made);
        assert!(Arc::ptr_eq(&a.model, &b.model), "a hit is the very instance, so the GPU copy is kept");
        assert_eq!(made.get(), 1);
        // The options are part of the key.
        let other = ModelOptions { skip_broken_materials: true, ..ModelOptions::default() };
        let c = rig.get("k", &other, &[], &made);
        assert!(!Arc::ptr_eq(&a.model, &c.model));
        assert_eq!(made.get(), 2);
    }

    #[test]
    fn ap_prev_50_six_prepared_models_are_kept_and_the_least_recently_used_goes() {
        let rig = rig();
        let made = std::cell::Cell::new(0);
        let o = ModelOptions::default();
        let first = rig.get("m0", &o, &[], &made);
        for i in 1..PREPARED_CAPACITY {
            rig.get(&format!("m{i}"), &o, &[], &made);
        }
        assert_eq!(rig.cache.len(), PREPARED_CAPACITY);
        // Using m0 makes it the newest, so the seventh model pushes out m1, not m0.
        assert!(Arc::ptr_eq(&rig.get("m0", &o, &[], &made).model, &first.model));
        rig.get("m6", &o, &[], &made);
        assert_eq!(rig.cache.len(), PREPARED_CAPACITY);
        let before = made.get();
        assert!(Arc::ptr_eq(&rig.get("m0", &o, &[], &made).model, &first.model));
        assert_eq!(made.get(), before, "m0 is still cached");
        rig.get("m1", &o, &[], &made);
        assert_eq!(made.get(), before + 1, "m1 was evicted and is prepared again");
    }

    #[test]
    fn ap_prev_50_a_changed_source_file_prepares_again_and_an_unchanged_one_does_not() {
        let rig = rig();
        let made = std::cell::Cell::new(0);
        let o = ModelOptions::default();
        // The LOD exports and image sources of a model are files named to the cache the same way.
        let lod = rig.dir.path().join("model_export").join("lod0.xmodel_bin");
        std::fs::create_dir_all(lod.parent().expect("parent")).expect("folder");
        std::fs::write(&lod, b"a").expect("write");
        let files = [lod.clone()];
        let a = rig.get("k", &o, &files, &made);
        assert!(Arc::ptr_eq(&a.model, &rig.get("k", &o, &files, &made).model));
        assert_eq!(made.get(), 1);
        // A later modification time: reused no more.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&lod).expect("open").set_modified(later).expect("touch");
        let b = rig.get("k", &o, &files, &made);
        assert!(!Arc::ptr_eq(&a.model, &b.model));
        assert_eq!(made.get(), 2);
        // A missing file counts as a change too (and is stable once it is gone).
        std::fs::remove_file(&lod).expect("remove");
        rig.get("k", &o, &files, &made);
        assert_eq!(made.get(), 3);
        rig.get("k", &o, &files, &made);
        assert_eq!(made.get(), 3);
    }

    #[test]
    fn ap_prev_50_forget_drops_a_key_and_a_model_without_custom_shaders_has_no_shader_sources() {
        let rig = rig();
        let made = std::cell::Cell::new(0);
        let o = ModelOptions::default();
        let a = rig.get("k", &o, &[], &made);
        assert!(shader_sources(&a.model).is_empty());
        rig.cache.forget("K");
        assert!(rig.cache.is_empty());
        rig.get("k", &o, &[], &made);
        assert_eq!(made.get(), 2);
    }

    #[test]
    fn clear_and_invalidate_disk_drop_cached_models_and_missing_sources_bust_cache() {
        let rig = rig();
        let made = std::cell::Cell::new(0);
        let o = ModelOptions::default();

        // invalidate_disk busts reuse even when no source files or overlay entries changed.
        let a = rig.get("k", &o, &[], &made);
        assert!(Arc::ptr_eq(&a.model, &rig.get("k", &o, &[], &made).model));
        assert_eq!(made.get(), 1);
        rig.lookup.invalidate_disk();
        let b = rig.get("k", &o, &[], &made);
        assert!(!Arc::ptr_eq(&a.model, &b.model));
        assert_eq!(made.get(), 2);

        // clear drops every cached model.
        rig.cache.clear();
        assert!(rig.cache.is_empty());
        let c = rig.get("k", &o, &[], &made);
        assert!(!Arc::ptr_eq(&b.model, &c.model));
        assert_eq!(made.get(), 3);

        // A missing image source file's candidate path is watched, so creating it later busts the cache.
        let img = GdtEntry {
            name: "missing_img".into(),
            gdf: Some("image.gdf".into()),
            parent: None,
            fields: HashMap::from([("baseImage".into(), "texture_assets/new_tex.tif".into())]),
            source_file: "t.gdt".into(),
        };
        let candidates = source_files(&rig.data, &img);
        assert!(!candidates.is_empty(), "missing image source still yields candidate paths");
        assert!(candidates.iter().any(|p| p.ends_with("new_tex.tif")));
    }

    #[test]
    fn disk_invalidation_during_prepare_prevents_caching_stale_result() {
        let rig = rig();
        let made = std::cell::Cell::new(0);
        let o = ModelOptions::default();
        let _ = rig
            .cache
            .reuse(&rig.data, &rig.lookup, "raced", &o, &[], || {
                made.set(made.get() + 1);
                rig.lookup.invalidate_disk();
                Ok(empty_model("raced"))
            })
            .expect("prepared");
        assert!(rig.cache.is_empty(), "result built before invalidate_disk must not be cached");
        rig.get("raced", &o, &[], &made);
        assert_eq!(made.get(), 2);
    }
}
