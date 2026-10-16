//! Apex's file effects, as far as they are ported: finding the Black Ops III install, listing its GDTs, keeping a
//! backup of each GDT before a save, and the guard that keeps tests from writing outside their temp folder.
//!
//! Every effect reads the machine once into a plain inputs value (the environment, the registry, the clock) and
//! decides from that, so the rules are testable with fake inputs and temp folders.

mod backup;
mod catalog;
mod guard;
mod install;
mod probe;
mod steam;
mod text;

pub use backup::{BackupStore, DEFAULT_KEEP, SIDECAR_EXTENSION, StoreError};
pub use catalog::{DEFAULT_DIRS, DIR_LIST_FILE, GdtSource, enumerate_gdts, enumerate_gdts_in, gdt_roots, gdt_roots_in};
pub use guard::{WRITE_ROOT_VARIABLE, WriteGuard, WriteOutsideRoot};
pub use install::{
    CheckResult, DetectInputs, GameEnvironment, LocateError, PROBE_TIMEOUT, REQUIRED_FOLDERS, check, locate,
};
pub use probe::{FsProbe, Probe};
pub use steam::{SteamRegistry, parse_library_folders};
pub use text::normalize;
