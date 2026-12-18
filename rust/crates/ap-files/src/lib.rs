//! Apex's file effects, as far as they are ported: finding the Black Ops III install, listing its GDTs, keeping a
//! backup of each GDT before a save, the guard that keeps tests from writing outside their temp folder, and the
//! staged, verified save itself.
//!
//! Every effect reads the machine once into a plain inputs value (the environment, the registry, the clock) and
//! decides from that, so the rules are testable with fake inputs and temp folders.

mod backup;
mod catalog;
pub mod crash;
pub mod field_files;
pub mod components;
mod guard;
mod install;
#[cfg(windows)]
pub mod links;
#[cfg(windows)]
pub mod load;
#[cfg(windows)]
pub mod sources;
mod probe;
pub mod radiant;
#[cfg(windows)]
mod save;
pub mod session;
pub mod settings;
pub mod shipped;
pub mod snapshot;
#[cfg(windows)]
mod stamp;
mod steam;
mod text;
mod wait;
#[cfg(windows)]
pub mod watcher;

pub use backup::{BackupStore, DEFAULT_KEEP, NewestBackup, SIDECAR_EXTENSION, StoreError};
pub use catalog::{DEFAULT_DIRS, DIR_LIST_FILE, GdtSource, enumerate_gdts, enumerate_gdts_in, gdt_roots, gdt_roots_in};
pub use guard::{WRITE_ROOT_VARIABLE, WriteGuard, WriteOutsideRoot};
pub use install::{
    CheckResult, DetectInputs, GameEnvironment, LocateError, PROBE_TIMEOUT, REQUIRED_FOLDERS, check, locate,
};
pub use probe::{FsProbe, Probe};
#[cfg(windows)]
pub use save::{
    DEFAULT_SWAP_RETRY_BUDGET, FileResult, GdtSaveService, Interrupted, SWAP_FIRST_WAIT, SWAP_MAX_WAIT, SaveError,
    SaveHook, SaveHooks, SaveRequest, SaveResult, SaveStatus, TEMP_SUFFIX, recover_removed_sidecar, temp_path,
};
#[cfg(windows)]
pub use stamp::GdtStamp;
pub use steam::{SteamRegistry, parse_library_folders};
pub use text::normalize;
pub use wait::{ThreadWaiter, Waiter};
