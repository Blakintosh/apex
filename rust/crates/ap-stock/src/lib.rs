//! Apex's stock library: Black Ops III's shipped assets, through the external `stocklib.exe` helper and its `stock.db`.
//!
//! Three layers, from the data up:
//!
//! - [`StockDb`] reads `stock.db` (the helper's SQLite index) read-only: the search with its ranking and paging, the
//!   zones of an asset, shipped-name checks. Pure reads; every call opens and closes its own connection.
//! - [`StockHelper`] runs `stocklib serve` and speaks its JSON-lines protocol: requests with ids, progress events,
//!   cancel, shutdown, a ceiling on a line's length. [`StockLibrary`] builds on it: finds the helper, keeps the state
//!   machine ([`StockState`]), refreshes the index in the background, and answers the [`StockBackend`] methods.
//! - The models and helpers the stock views are made of: dependency closures, clone results, the sound list and its
//!   copy into `sound_assets`, the header words, the targets a clone can go to.
//!
//! Calls block their caller (they are the work of a background thread) and take a [`CancelToken`]. The environment is
//! read once into a [`StockEnv`]; everything else takes paths as arguments, so tests run against temp folders and a
//! fake helper. Nothing here touches `%LOCALAPPDATA%\BO3ModTools` or an install unless the caller points it there.

mod backend;
#[cfg(windows)]
mod cache;
mod db;
mod error;
#[cfg(windows)]
mod gdtdb;
mod header;
#[cfg(windows)]
mod helper;
#[cfg(windows)]
mod index;
mod install_path;
mod json;
mod lines;
#[cfg(windows)]
mod library;
mod models;
mod origin;
#[cfg(windows)]
mod preview;
#[cfg(windows)]
mod proc;
#[cfg(windows)]
mod requests;
mod sound_copier;
mod sound_csv;
mod sound_targets;
mod sounds;
mod status;
mod sync;
pub mod targets;
pub mod types;
pub mod zone_file;

pub use backend::{DepsRequest, ProgressHandler, SoundExportRequest, StockBackend, StockExtractRequest, StockProgress};
pub use db::{
    AlwaysLoaded, BUSY_TIMEOUT, DbError, LocalOverrides, SCHEMA_VERSION, StockDb, StockHit, StockMeta, StockQuery, StockResult,
    StockSearchState, escape_like,
};
pub use error::StockError;
#[cfg(windows)]
pub use gdtdb::{GdtDbUpdate, UPDATE_TIMEOUT, run as run_gdtdb_update};
pub use header::StockHeader;
#[cfg(windows)]
pub use helper::{EventHandler, HelperSettings, STDERR_KEEP, StockHelper, WRITING_METHODS};
#[cfg(windows)]
pub use index::{PROGRESS_INTERVAL, ProgressThrottle, progress_text};
pub use install_path::{PATH_VARIABLE, STOCK_DIR_VARIABLE, StockEnv, canonical, hash_canonical, install_hash};
#[cfg(windows)]
pub use library::{StockEvent, StockLibrary, StockState};
pub use models::{
    StockCacheResult, StockClass, StockDepNode, StockDeps, StockDescription, StockExtractResult, StockFile, StockNaming, StockRef,
    StockRename, StockSkipped, StockUndoResult,
};
pub use origin::StockOrigin;
#[cfg(windows)]
pub use preview::{PREPARING_TEXT, StockPreviewSource, StockSoundPreview};
pub use sound_copier::{
    DEFAULT_BUS, NEW_FILE_NAME, SoundCopyError, StockSoundCopyPlan, StockSoundCopyResult, StockSoundUndoResult, copy as copy_sound,
    preview_rows, problems as sound_copy_problems, safe_name, storage_column, undo as undo_sound_copy,
};
pub use sound_csv::read_csv;
pub use sound_targets::{MAX_CSVS, SoundCsvChoice, csv_choices};
pub use sounds::{StockSoundDef, StockSoundDefs, StockSoundExport, StockSoundItem, StockSoundPage, StockSoundQuery};
pub use status::{StockOtherComponent, StockStatus, StockVerdict};
pub use sync::CancelToken;
pub use targets::CloneTarget;
