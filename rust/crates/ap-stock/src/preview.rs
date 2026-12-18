//! What a preview of a stock asset needs besides the asset (AP-LIB-12, AP-SND-21): the helper writes the preview caches
//! on the first view ([`StockPreviewSource::ensure`]) and everything after reads them from the stock `toolsgfx`
//! folder; and a stock sound is heard from a wav the helper exported into a session folder ([`StockSoundPreview`]).
//! Playing the wav is the app's audio output, not this crate's.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use crate::backend::{SoundExportRequest, StockBackend};
use crate::error::StockError;
use crate::library::StockLibrary;
use crate::origin::StockOrigin;
use crate::sound_copier::safe_name;
use crate::sync::CancelToken;
use crate::types::{self, manifest_file_name};

/// Shown while the first view's caches are being written.
pub const PREPARING_TEXT: &str = "Preparing preview (first view only)…";

/// What a preview of one stock asset reads. One per preview.
pub struct StockPreviewSource {
    library: StockLibrary,
    origin: StockOrigin,
}

impl StockPreviewSource {
    pub fn new(library: StockLibrary, origin: StockOrigin) -> Self {
        Self { library, origin }
    }

    pub fn origin(&self) -> &StockOrigin {
        &self.origin
    }

    pub fn kind(&self) -> String {
        self.origin.kind()
    }

    /// The name as a GDT writes it (a material without its techset folder).
    pub fn name(&self) -> &str {
        types::bare_name(&self.origin.engine_type, &self.origin.name)
    }

    /// The first view: the caches are not there yet, so the helper has to read the game's files.
    pub fn needs_helper(&self) -> bool {
        !self.library.is_cached(&self.origin.engine_type, &self.origin.name)
    }

    /// Writes the caches when they are not there. `Ok(None)` when the preview can load; `Ok(Some(line))` saying why it
    /// can't (no helper, the helper failed, the asset has nothing to draw); `Err(Cancelled)` when cancelled.
    pub fn ensure(&self, cancel: &CancelToken) -> Result<Option<String>, StockError> {
        match self.library.cache(&self.origin.engine_type, &self.origin.name, cancel) {
            Ok(result) => Ok(if self.library.is_cached(&self.origin.engine_type, &self.origin.name) {
                None
            } else {
                let why = result.skipped.first().map_or_else(|| ".".to_owned(), |s| format!(": {s}"));
                Some(format!("The stock helper wrote no preview for this asset{why}"))
            }),
            Err(StockError::Helper { message, .. }) => Ok(Some(message)),
            Err(StockError::Timeout) => Ok(Some("The stock helper isn't answering.".to_owned())),
            Err(StockError::Cancelled) => Err(StockError::Cancelled),
        }
    }

    /// The asset's fields as the cache manifest has them (the same ones `describe` reads), so a preview does not wait
    /// for the helper to answer a field read; None until the asset is cached.
    pub fn manifest_fields(&self) -> Option<BTreeMap<String, String>> {
        let kind = self.kind();
        if !StockLibrary::has_preview_cache(&kind) {
            return None;
        }
        let manifest = self.library.manifest_path(&self.origin.engine_type, &self.origin.name)?;
        let text = fs::read(&manifest).ok()?;
        let root: Value = serde_json::from_slice(&text).ok()?;
        let fields = root.get("fields")?.as_object()?;
        Some(
            fields
                .iter()
                .map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_owned)))
                .collect(),
        )
    }

    /// The cache file of a stock image (read from its manifest), or None when it is not cached.
    pub fn image_file(&self, image_name: &str) -> Option<PathBuf> {
        let root = self.library.cache_root()?;
        let manifest = root.join("manifest").join("image").join(format!("{}.json", manifest_file_name(image_name)));
        let root_json: Value = serde_json::from_slice(&fs::read(manifest).ok()?).ok()?;
        root_json.get("files")?.as_array()?.iter().filter_map(Value::as_str).filter(|r| !r.is_empty()).map(|r| root.join(r)).find(|p| p.is_file())
    }
}

/// Hearing a stock sound: the helper writes one variant to a temp wav (`sound_export`, decoded to 16 bit). A variant
/// exported once is kept for the session, so playing it again starts at once. The folder goes with the preview.
pub struct StockSoundPreview {
    backend: Arc<dyn StockBackend>,
    folder: PathBuf,
}

impl StockSoundPreview {
    /// The longest the output plays one sound (it decodes no more than this).
    pub const MAX_SECONDS: u32 = 20;

    /// `folder` is where the wavs go; [`StockSoundPreview::session_folder`] is the app's.
    pub fn new(backend: Arc<dyn StockBackend>, folder: PathBuf) -> Self {
        Self { backend, folder }
    }

    /// `<temp>\apex-stock-sounds\<pid>`: one folder per running Apex.
    pub fn session_folder(temp: &Path, pid: u32) -> PathBuf {
        temp.join("apex-stock-sounds").join(pid.to_string())
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The wav of a variant, exported now unless an earlier play already did.
    pub fn export(&self, name: &str, zone: Option<&str>, variant: i32, cancel: &CancelToken) -> Result<PathBuf, StockError> {
        let io = |e: std::io::Error| StockError::helper(e.to_string());
        fs::create_dir_all(&self.folder).map_err(io)?;
        let path = self.folder.join(format!("{}_{}_{variant}.wav", safe_name(name), safe_name(zone.unwrap_or("any"))));
        if fs::metadata(&path).is_ok_and(|m| m.len() > 44) {
            return Ok(path);
        }
        let export = self.backend.sound_export(
            &SoundExportRequest {
                name: name.to_owned(),
                zone: zone.map(str::to_owned),
                variant,
                format: "wav".to_owned(),
                out_path: path.to_string_lossy().into_owned(),
            },
            cancel,
        )?;
        let written = if export.path.is_empty() { path.clone() } else { PathBuf::from(&export.path) };
        if !written.is_file() {
            return Err(StockError::helper("The helper did not write the sound."));
        }
        if !same_path(&written, &path) {
            fs::rename(&written, &path).map_err(io)?;
        }
        Ok(path)
    }

    /// Deletes the session folder. A file the output still holds stays; the temp folder is the system's to clean.
    pub fn clear(&self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

impl Drop for StockSoundPreview {
    fn drop(&mut self) {
        self.clear();
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    let full = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().to_lowercase();
    full(a) == full(b)
}
