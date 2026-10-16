//! [`StockLibrary`] as a [`StockBackend`]: each method builds the helper's request (AP-LIB-03, docs/protocol.md), sends it
//! and reads the answer. A backend set on the library answers instead (checks).

use serde_json::{Map, Value, json};

use crate::backend::{DepsRequest, ProgressHandler, SoundExportRequest, StockBackend, StockExtractRequest, StockProgress};
use crate::error::StockError;
use crate::helper::EventHandler;
use crate::library::StockLibrary;
use crate::models::{StockDeps, StockDescription, StockExtractResult, StockUndoResult};
use crate::sounds::{StockSoundDefs, StockSoundExport, StockSoundPage, StockSoundQuery};
use crate::status::StockStatus;
use crate::sync::CancelToken;

/// Sets `key` when `value` is a non-empty string.
fn put_text(args: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(text) = value.filter(|t| !t.is_empty()) {
        args.insert(key.to_owned(), json!(text));
    }
}

/// Sets `key` to true when `on`.
fn put_flag(args: &mut Map<String, Value>, key: &str, on: bool) {
    if on {
        args.insert(key.to_owned(), json!(true));
    }
}

/// The helper's `deps` parameters.
pub(crate) fn deps_params(request: &DepsRequest) -> Map<String, Value> {
    let mut args = Map::new();
    args.insert("type".to_owned(), json!(request.asset_type));
    args.insert("name".to_owned(), json!(request.name));
    args.insert("map".to_owned(), json!(request.map));
    put_text(&mut args, "zone", request.zone.as_deref());
    put_text(&mut args, "prefix", request.prefix.as_deref());
    put_flag(&mut args, "rename_all", request.rename_all);
    put_flag(&mut args, "carry", request.carry);
    args
}

/// The helper's `extract` parameters.
pub(crate) fn extract_params(request: &StockExtractRequest) -> Map<String, Value> {
    let mut args = Map::new();
    args.insert("type".to_owned(), json!(request.asset_type));
    args.insert("name".to_owned(), json!(request.name));
    args.insert("map".to_owned(), json!(request.map));
    put_text(&mut args, "gdt", request.gdt.as_deref());
    put_text(&mut args, "zone", request.zone.as_deref());
    put_text(&mut args, "prefix", request.prefix.as_deref());
    put_flag(&mut args, "keep_name", request.keep_name);
    put_flag(&mut args, "rename_all", request.rename_all);
    put_flag(&mut args, "clear_camo", request.clear_camo);
    put_flag(&mut args, "dry_run", request.dry_run);
    args
}

/// The helper's `sounds` parameters.
pub(crate) fn sounds_params(query: &StockSoundQuery) -> Map<String, Value> {
    let mut args = Map::new();
    args.insert("group".to_owned(), json!(query.group));
    args.insert("limit".to_owned(), json!(query.limit));
    args.insert("offset".to_owned(), json!(query.offset));
    put_text(&mut args, "q", Some(&query.query));
    put_text(&mut args, "zone", query.zone.as_deref());
    put_text(&mut args, "lang", query.lang.as_deref());
    put_text(&mut args, "status", query.status.as_deref());
    args
}

/// A clone's progress events as steps: an `asset` event names the asset and how far along, a `convert` event the
/// conversion; others are not progress.
pub(crate) fn extract_event_handler(progress: Option<ProgressHandler>) -> Option<EventHandler> {
    let progress = progress?;
    Some(std::sync::Arc::new(move |e: &Value| {
        let text = |key: &str| e.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        let number = |key: &str| e.get(key).and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).unwrap_or(0);
        match e.get("event").and_then(Value::as_str) {
            Some("asset") => progress(StockProgress { what: text("name"), done: number("done"), total: number("total") }),
            Some("convert") => progress(StockProgress { what: format!("Converting {}", text("what")), done: 0, total: 0 }),
            _ => {}
        }
    }))
}

impl StockBackend for StockLibrary {
    fn deps(&self, request: &DepsRequest, cancel: &CancelToken) -> Result<StockDeps, StockError> {
        if let Some(fake) = self.backend() {
            return fake.deps(request, cancel);
        }
        StockDeps::parse(&self.call("deps", Some(deps_params(request)), None, cancel)?)
    }

    fn extract(
        &self,
        request: &StockExtractRequest,
        progress: Option<ProgressHandler>,
        cancel: &CancelToken,
    ) -> Result<StockExtractResult, StockError> {
        if let Some(fake) = self.backend() {
            return fake.extract(request, progress, cancel);
        }
        let answer = self.call("extract", Some(extract_params(request)), extract_event_handler(progress), cancel)?;
        StockExtractResult::parse(&answer)
    }

    fn undo(&self, manifest: &str, cancel: &CancelToken) -> Result<StockUndoResult, StockError> {
        if let Some(fake) = self.backend() {
            return fake.undo(manifest, cancel);
        }
        let mut args = Map::new();
        args.insert("manifest".to_owned(), json!(manifest));
        StockUndoResult::parse(&self.call("undo", Some(args), None, cancel)?)
    }

    fn describe(&self, asset_type: &str, name: &str, zone: Option<&str>, cancel: &CancelToken) -> Result<StockDescription, StockError> {
        if let Some(fake) = self.backend() {
            return fake.describe(asset_type, name, zone, cancel);
        }
        let mut args = Map::new();
        args.insert("type".to_owned(), json!(asset_type));
        args.insert("name".to_owned(), json!(name));
        put_text(&mut args, "zone", zone);
        StockDescription::parse(&self.call("describe", Some(args), None, cancel)?)
    }

    fn status(&self, project: Option<&str>, cancel: &CancelToken) -> Result<StockStatus, StockError> {
        self.status_of(project, cancel)
    }

    fn sounds(&self, query: &StockSoundQuery, cancel: &CancelToken) -> Result<StockSoundPage, StockError> {
        if let Some(fake) = self.backend() {
            return fake.sounds(query, cancel);
        }
        Ok(StockSoundPage::parse(&self.call("sounds", Some(sounds_params(query)), None, cancel)?))
    }

    fn sound(&self, name: &str, cancel: &CancelToken) -> Result<StockSoundDefs, StockError> {
        if let Some(fake) = self.backend() {
            return fake.sound(name, cancel);
        }
        let mut args = Map::new();
        args.insert("name".to_owned(), json!(name));
        Ok(StockSoundDefs::parse(&self.call("sound", Some(args), None, cancel)?))
    }

    fn sound_export(&self, request: &SoundExportRequest, cancel: &CancelToken) -> Result<StockSoundExport, StockError> {
        if let Some(fake) = self.backend() {
            return fake.sound_export(request, cancel);
        }
        let mut args = Map::new();
        args.insert("name".to_owned(), json!(request.name));
        args.insert("variant".to_owned(), json!(request.variant));
        args.insert("format".to_owned(), json!(request.format));
        args.insert("out".to_owned(), json!(request.out_path));
        put_text(&mut args, "zone", request.zone.as_deref());
        Ok(StockSoundExport::parse(&self.call("sound_export", Some(args), None, cancel)?))
    }
}
