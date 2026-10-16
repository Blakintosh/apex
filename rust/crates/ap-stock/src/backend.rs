//! The stock helper's work that needs the game's fastfiles, behind a trait so the checks (and tests) can answer without
//! the helper (C# `IStockBackend`).

use std::sync::Arc;

use crate::error::StockError;
use crate::models::{StockDeps, StockDescription, StockExtractResult, StockUndoResult};
use crate::sounds::{StockSoundDefs, StockSoundExport, StockSoundPage, StockSoundQuery};
use crate::status::StockStatus;
use crate::sync::CancelToken;

/// What `deps` is asked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DepsRequest {
    pub asset_type: String,
    pub name: String,
    pub map: String,
    pub zone: Option<String>,
    pub prefix: Option<String>,
    pub rename_all: bool,
    /// Classify for a build with Dragon's stock carry (class `carried`) instead of for a clone.
    pub carry: bool,
}

/// What a clone should do, as the dialog collects it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StockExtractRequest {
    pub asset_type: String,
    pub name: String,
    pub map: String,
    pub gdt: Option<String>,
    pub zone: Option<String>,
    pub prefix: Option<String>,
    pub keep_name: bool,
    pub rename_all: bool,
    pub clear_camo: bool,
    pub dry_run: bool,
}

/// What `sound_export` is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundExportRequest {
    pub name: String,
    pub zone: Option<String>,
    pub variant: i32,
    /// "flac" (the bank's stream untouched) or "wav".
    pub format: String,
    /// The file to write.
    pub out_path: String,
}

/// Progress of a clone: the asset being written and how far along.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockProgress {
    pub what: String,
    pub done: i32,
    pub total: i32,
}

/// Called with each step of a clone, on the thread that reads the helper's pipe.
pub type ProgressHandler = Arc<dyn Fn(StockProgress) + Send + Sync>;

const NO_SOUNDS: &str = "This backend has no sounds.";

/// Everything the stock features ask of the helper. [`crate::StockLibrary`] is the real one; tests and the harness
/// supply others. Every call blocks until it answers or `cancel` fires.
pub trait StockBackend: Send + Sync {
    fn deps(&self, request: &DepsRequest, cancel: &CancelToken) -> Result<StockDeps, StockError>;

    fn extract(
        &self,
        request: &StockExtractRequest,
        progress: Option<ProgressHandler>,
        cancel: &CancelToken,
    ) -> Result<StockExtractResult, StockError>;

    fn undo(&self, manifest: &str, cancel: &CancelToken) -> Result<StockUndoResult, StockError>;

    fn describe(&self, asset_type: &str, name: &str, zone: Option<&str>, cancel: &CancelToken) -> Result<StockDescription, StockError>;

    /// What the install has and what each feature may do (the helper's `status`). A backend that does not know says
    /// it can't be used directly.
    fn status(&self, _project: Option<&str>, _cancel: &CancelToken) -> Result<StockStatus, StockError> {
        Ok(StockStatus::unknown("This backend does not report the install's components.", ""))
    }

    /// The shipped sound aliases, grouped or by definition (the helper's `sounds`).
    fn sounds(&self, _query: &StockSoundQuery, _cancel: &CancelToken) -> Result<StockSoundPage, StockError> {
        Err(StockError::helper(NO_SOUNDS))
    }

    /// Every definition of one alias (the helper's `sound`).
    fn sound(&self, _name: &str, _cancel: &CancelToken) -> Result<StockSoundDefs, StockError> {
        Err(StockError::helper(NO_SOUNDS))
    }

    /// Writes one variant of an alias's audio to a file (the helper's `sound_export`).
    fn sound_export(&self, _request: &SoundExportRequest, _cancel: &CancelToken) -> Result<StockSoundExport, StockError> {
        Err(StockError::helper(NO_SOUNDS))
    }
}
