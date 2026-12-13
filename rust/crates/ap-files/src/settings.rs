//! Apex's per-user preferences, `%APPDATA%\Apex\ui.json` (C# `Services/UiSettings.cs`, AP-SET): pane sizes and
//! visibility, explorer grouping, pinned assets and GDTs, recents, the paths Locate... and the stock helper left, and
//! the other conveniences. They are never asset data.
//!
//! * [`UiSettings`] is the model, field for field 0.4.4's, so the port reads 0.4.4's file as it is (AP-SET-12) and
//!   0.4.4 reads the port's (it ignores `SchemaVersion`).
//! * [`DataEnv`] decides where the files live and whether any are kept; the environment is read once, in
//!   [`DataEnv::from_system`]. `APEX_DATA_DIR` (new) keeps everything in one folder so development and tests never
//!   touch the real `%APPDATA%\Apex`.
//! * [`load`] and [`SettingsWriter`] are the fixed file handling: atomic writes that keep `ui.json.bak`, a damaged file
//!   moved aside and the backup restored, a locked file blocking writes for the session. See [`load`]'s module.
//!
//! [`SettingsStore`] ties the three together for the app.

mod json;
mod load;
mod model;
mod paths;
#[cfg(test)]
mod tests;
mod writer;

use std::io;
use std::sync::Arc;
use std::time::SystemTime;

pub use json::{ParseError, parse, to_json};
pub use load::{BlockReason, LoadOutcome, Loaded, WritesBlocked, load};
pub use model::{
    DockHeights, EXPLORER_DEFAULT_WIDTH, ExplorerFilters, EXPLORER_WIDTH_RANGE, PREVIEW_HEIGHT_RANGE, RECENT_MAX, RIGHT_COLUMN_WIDTH_RANGE, RecentEntry,
    SCHEMA_VERSION, Timestamp, UiSettings, WindowPlacement,
};
pub use paths::{
    APP_FOLDER, DEV_FOLDER, RELEASE_FOLDER, folder_name, is_release_build,
    DATA_DIR_VARIABLE, DataEnv, DataFolders, FILE_NAME, FORCE_MOCK_VARIABLE, NO_PERSIST_VARIABLE, SETTINGS_DIR_VARIABLE,
    args_ask_for_mock, mock_forced, request_mock,
};
pub use writer::{DEBOUNCE, SaveError, SettingsWriter, WriteEvent, write_atomic};

use crate::wait::Waiter;

/// The settings as loaded at start-up, and the writer that keeps them. In a run that keeps no files (mock data,
/// `APEX_NO_PERSIST=1`) the settings are defaults and nothing is ever written.
pub struct SettingsStore {
    loaded: Loaded,
    writer: Option<SettingsWriter>,
}

impl SettingsStore {
    /// Loads `ui.json` from `folders` (`None`: a run that keeps no files) and starts its writer.
    pub fn open(folders: Option<&DataFolders>, now: SystemTime, waiter: &dyn Waiter) -> io::Result<Self> {
        let Some(folders) = folders else {
            return Ok(Self {
                loaded: Loaded { settings: UiSettings::default(), outcome: LoadOutcome::Missing },
                writer: None,
            });
        };
        let path = folders.settings_file();
        let loaded = load(&path, now, waiter);
        let writer = SettingsWriter::spawn(path, loaded.outcome.writes_blocked().cloned(), DEBOUNCE, None)?;
        Ok(Self { loaded, writer: Some(writer) })
    }

    /// The settings the app starts with.
    #[must_use]
    pub fn settings(&self) -> &UiSettings {
        &self.loaded.settings
    }

    /// How the load went, for the notice the app shows when the file was damaged or is locked.
    #[must_use]
    pub fn outcome(&self) -> &LoadOutcome {
        &self.loaded.outcome
    }

    /// Queues a snapshot; it is written a second after the last one.
    pub fn submit(&self, settings: Arc<UiSettings>) {
        if let Some(writer) = &self.writer {
            writer.submit(settings);
        }
    }

    /// Writes this snapshot now (AP-SET-05).
    pub fn save_now(&self, settings: Arc<UiSettings>) -> Result<(), SaveError> {
        self.writer.as_ref().map_or(Ok(()), |w| w.save_now(settings))
    }

    /// Writes the newest queued snapshot now (the window closing).
    pub fn flush(&self) -> Result<(), SaveError> {
        self.writer.as_ref().map_or(Ok(()), SettingsWriter::flush)
    }
}
