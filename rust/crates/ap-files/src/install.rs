//! Finding the Black Ops III install (C# `GameEnvironment`), read-only.
//!
//! An install is a folder holding both `deffiles` and `source_data`. The decision is a function of
//! [`DetectInputs`] and a [`Probe`]; only [`DetectInputs::from_system`] reads the environment and the registry.
//! Resolution order, first install wins:
//!
//! 1. `APEX_BO3_ROOT` (developer override),
//! 2. the root the user chose with Locate… (the caller remembers it and passes it in),
//! 3. `TA_TOOLS_PATH`: that folder and up to three parents (it may point at `...\bin`),
//! 4. each Steam library's `steamapps\common\Call of Duty Black Ops III`: Steam's own folder (HKCU `SteamPath`, else
//!    HKLM `InstallPath`), then every library `libraryfolders.vdf` lists.
//!
//! `APEX_FORCE_MOCK=1` overrides everything: nothing is available, so the app falls back to sample data.
//! `APEX_SIMULATE_NO_INSTALL=1` (harness only) skips 1, 3 and 4, so "not found" can be checked on a machine that has
//! the game; a remembered root still counts.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::probe::{Probe, within};
use crate::steam::{SteamRegistry, parse_library_folders};
use crate::text::{full_path, normalize};

/// How long one install probe may take before the folder counts as missing: a disconnected network drive otherwise
/// holds startup for the whole SMB timeout.
pub const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

/// The folders an install must hold, in the order a missing-folder message names them.
pub const REQUIRED_FOLDERS: [&str; 2] = ["deffiles", "source_data"];

/// Steam's folder name for Black Ops III; the mod tools install into the same folder.
const STEAM_FOLDER_NAME: &str = "Call of Duty Black Ops III";

/// The most folders [`locate`]'s downward search looks at, and how deep it goes.
const SEARCH_BUDGET: usize = 400;
const SEARCH_DEPTH: usize = 3;

/// Everything install detection starts from, read once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectInputs {
    /// `APEX_BO3_ROOT`.
    pub apex_bo3_root: Option<String>,
    /// `TA_TOOLS_PATH`.
    pub ta_tools_path: Option<String>,
    /// The Steam registry values.
    pub registry: SteamRegistry,
    /// `APEX_FORCE_MOCK` is `1`.
    pub force_mock: bool,
    /// `APEX_SIMULATE_NO_INSTALL` is `1`.
    pub simulate_no_install: bool,
    /// How long one folder check may take (default [`PROBE_TIMEOUT`]; tests shorten it).
    pub probe_timeout: Duration,
}

impl Default for DetectInputs {
    fn default() -> Self {
        Self {
            apex_bo3_root: None,
            ta_tools_path: None,
            registry: SteamRegistry::default(),
            force_mock: false,
            simulate_no_install: false,
            probe_timeout: PROBE_TIMEOUT,
        }
    }
}

impl DetectInputs {
    /// Inputs read from this machine: the environment variables and the Steam registry values.
    #[must_use]
    pub fn from_system() -> Self {
        let var = |name: &str| std::env::var(name).ok();
        let flag = |name: &str| var(name).is_some_and(|v| v == "1");
        Self {
            apex_bo3_root: var("APEX_BO3_ROOT"),
            ta_tools_path: var("TA_TOOLS_PATH"),
            registry: SteamRegistry::from_system(),
            force_mock: crate::settings::mock_forced(),
            simulate_no_install: flag("APEX_SIMULATE_NO_INSTALL"),
            probe_timeout: PROBE_TIMEOUT,
        }
    }
}

/// The resolved install (C# `GameEnvironment`): its root, or nothing when no candidate resolved or mock mode is forced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameEnvironment {
    bo3_root: Option<PathBuf>,
}

impl GameEnvironment {
    /// Resolves the install. `remembered_root` is the root the user chose with Locate… last time (settings); a
    /// remembered root that has since gone (drive unplugged, folder moved) falls through to detection.
    #[must_use]
    pub fn detect(inputs: &DetectInputs, remembered_root: Option<&str>, probe: &Arc<dyn Probe>) -> Self {
        if inputs.force_mock {
            return Self::default();
        }
        Self { bo3_root: resolve_root(inputs, remembered_root, probe) }
    }

    /// The install root, or `None` when no candidate resolved.
    #[must_use]
    pub fn bo3_root(&self) -> Option<&Path> {
        self.bo3_root.as_deref()
    }

    /// True when the root exists with `deffiles` and `source_data`, and mock mode is not forced.
    #[must_use]
    pub fn is_available(&self) -> bool {
        self.bo3_root.is_some()
    }

    /// `<root>\deffiles`.
    #[must_use]
    pub fn deffiles_dir(&self) -> Option<PathBuf> {
        self.under("deffiles")
    }

    /// Primary GDT root (recursive): `<root>\source_data`.
    #[must_use]
    pub fn source_data_dir(&self) -> Option<PathBuf> {
        self.under("source_data")
    }

    /// Per-model sidecar GDTs (recursive): `<root>\model_export`.
    #[must_use]
    pub fn model_export_dir(&self) -> Option<PathBuf> {
        self.under("model_export")
    }

    /// Animation GDTs (recursive): `<root>\xanim_export`.
    #[must_use]
    pub fn xanim_export_dir(&self) -> Option<PathBuf> {
        self.under("xanim_export")
    }

    fn under(&self, name: &str) -> Option<PathBuf> {
        self.bo3_root.as_ref().map(|root| root.join(name))
    }
}

/// What [`check`] found out about a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckResult {
    /// The install root: the folder itself, or the one or two levels above it that is an install.
    Install(PathBuf),
    /// Not an install, and the required folders it is missing, in [`REQUIRED_FOLDERS`] order.
    Missing(Vec<&'static str>),
    /// The folder did not answer within the probe timeout (a dead drive): nothing can be said about what it holds.
    Unreachable,
}

/// Whether `folder` is a usable install (C# `GameEnvironment.Check`). A folder picked one or two levels inside an
/// install (`bin`, `source_data\...`) resolves to the install itself. A blank or invalid path is missing both folders.
/// The whole walk is one probe against the timeout.
#[must_use]
pub fn check(folder: &str, inputs: &DetectInputs, probe: &Arc<dyn Probe>) -> CheckResult {
    let Some(dir) = normalize(folder) else {
        return CheckResult::Missing(REQUIRED_FOLDERS.to_vec());
    };
    let probe = Arc::clone(probe);
    let walked = within(inputs.probe_timeout, move || {
        let mut level = Some(dir.clone());
        for _ in 0..3 {
            let Some(candidate) = level else { break };
            if is_install_now(probe.as_ref(), &candidate) {
                return CheckResult::Install(candidate);
            }
            level = candidate.parent().map(Path::to_path_buf);
        }
        CheckResult::Missing(REQUIRED_FOLDERS.iter().copied().filter(|n| !probe.is_dir(&dir.join(n))).collect())
    });
    walked.unwrap_or(CheckResult::Unreachable)
}

fn is_install_now(probe: &dyn Probe, dir: &Path) -> bool {
    REQUIRED_FOLDERS.iter().all(|name| probe.is_dir(&dir.join(name)))
}

/// One folder check against the timeout; a folder that doesn't answer is not an install.
fn is_install(dir: &Path, inputs: &DetectInputs, probe: &Arc<dyn Probe>) -> bool {
    let (dir, probe) = (dir.to_path_buf(), Arc::clone(probe));
    within(inputs.probe_timeout, move || is_install_now(probe.as_ref(), &dir)).unwrap_or(false)
}

fn resolve_root(inputs: &DetectInputs, remembered: Option<&str>, probe: &Arc<dyn Probe>) -> Option<PathBuf> {
    let detect = !inputs.simulate_no_install;

    // APEX_BO3_ROOT is an explicit choice: when it's set but isn't an install, there is no install, rather than
    // whichever one detection finds next (0.4.4 fell through, so a typo silently opened another install; fixed:
    // `ap_boot_fix_a_wrong_apex_bo3_root_finds_no_install`).
    if detect && let Some(explicit) = inputs.apex_bo3_root.as_deref().and_then(normalize) {
        return is_install(&explicit, inputs, probe).then_some(explicit);
    }

    if let Some(remembered) = remembered.and_then(normalize)
        && is_install(&remembered, inputs, probe)
    {
        return Some(remembered);
    }

    if !detect {
        return None;
    }

    if let Some(from_tools) = resolve_from_tools_path(inputs, probe) {
        return Some(from_tools);
    }

    resolve_from_steam(inputs, probe)
}

/// `TA_TOOLS_PATH` may point at the root or a subdirectory (e.g. `...\bin`): the value itself, then up to three parents.
fn resolve_from_tools_path(inputs: &DetectInputs, probe: &Arc<dyn Probe>) -> Option<PathBuf> {
    let mut dir = normalize(inputs.ta_tools_path.as_deref()?);
    for _ in 0..4 {
        let candidate = dir?;
        if is_install(&candidate, inputs, probe) {
            return Some(candidate);
        }
        dir = candidate.parent().map(Path::to_path_buf);
    }
    None
}

/// Steam's own folder, then every library its `libraryfolders.vdf` lists; the first with an install at
/// `steamapps\common\Call of Duty Black Ops III`. The list is read only if Steam's own folder has none.
fn resolve_from_steam(inputs: &DetectInputs, probe: &Arc<dyn Probe>) -> Option<PathBuf> {
    let steam = steam_install_path(&inputs.registry, probe.as_ref())?;
    let in_library = |library: &Path| {
        let candidate = library.join("steamapps").join("common").join(STEAM_FOLDER_NAME);
        is_install(&candidate, inputs, probe).then_some(candidate)
    };
    if let Some(found) = in_library(&steam) {
        return Some(found);
    }
    // An unreadable library list just means fewer places to look.
    let vdf = probe.read_to_string(&steam.join("steamapps").join("libraryfolders.vdf"))?;
    parse_library_folders(&vdf).iter().find_map(|library| in_library(library))
}

/// Steam's folder: HKCU `SteamPath` when that folder exists, else HKLM `InstallPath` when it does.
fn steam_install_path(registry: &SteamRegistry, probe: &dyn Probe) -> Option<PathBuf> {
    [registry.user_steam_path.as_deref(), registry.machine_install_path.as_deref()]
        .into_iter()
        .flatten()
        .find(|path| probe.is_dir(Path::new(path)))
        .and_then(full_path)
}

/// Why a folder picked with Locate… isn't used. `Display` is the message the not-found card shows.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LocateError {
    /// The folder did not answer in time.
    #[error("Apex couldn't reach {name}. Check the drive is connected, or choose another folder.")]
    Unreachable {
        /// The folder's name (or its whole path when it has no name).
        name: String,
    },
    /// No install in, above or below the folder.
    #[error(
        "No {} folder in {name}. Choose the Black Ops III folder the mod tools are installed in.",
        .missing.join(" or ")
    )]
    NotAnInstall {
        /// What the folder lacks, in [`REQUIRED_FOLDERS`] order.
        missing: Vec<&'static str>,
        /// The folder's name (or its whole path when it has no name).
        name: String,
    },
    /// The folder looked like an install but resolving it failed (mock mode forced, or it went away).
    #[error("Apex couldn't read that folder. Choose the Black Ops III folder the mod tools are installed in.")]
    Unreadable,
}

/// Uses `folder` as the install if it is one (C# `MainViewModel.TryUseInstall`, without the view-model state).
///
/// Picked a level or two inside the install, [`check`] finds it above; picked the folder that holds it (`steamapps\common`,
/// a Steam library), it is found up to three levels below, looking at no more than 400 folders within the probe timeout.
/// The caller remembers `GameEnvironment::bo3_root` and starts loading.
///
/// # Errors
/// [`LocateError`] says what is wrong with the folder, in the words the card shows.
pub fn locate(folder: &str, inputs: &DetectInputs, probe: &Arc<dyn Probe>) -> Result<GameEnvironment, LocateError> {
    let (root, missing) = match check(folder, inputs, probe) {
        CheckResult::Install(root) => (Some(root), Vec::new()),
        CheckResult::Missing(missing) if !missing.is_empty() => (install_below(folder, inputs, probe), missing),
        CheckResult::Missing(_) | CheckResult::Unreachable => (None, Vec::new()),
    };
    let Some(root) = root else {
        let name = display_name(folder);
        return Err(if missing.is_empty() {
            LocateError::Unreachable { name }
        } else {
            LocateError::NotAnInstall { missing, name }
        });
    };

    // Resolved again from the root, so APEX_BO3_ROOT still outranks what was picked, as in the app.
    let env = GameEnvironment::detect(inputs, Some(&root.to_string_lossy()), probe);
    if env.is_available() { Ok(env) } else { Err(LocateError::Unreadable) }
}

/// The last part of the folder as the user typed it, or all of it when there is none (`D:\`).
fn display_name(folder: &str) -> String {
    let trimmed = folder.trim_end_matches(['\\', '/']);
    let name = trimmed.rsplit(['\\', '/', ':']).next().unwrap_or_default();
    if name.is_empty() { folder.to_owned() } else { name.to_owned() }
}

/// The install inside `folder`, up to three levels down, or `None`. Gives up past 400 folders or the probe timeout.
/// The levels are listed in the order the filesystem gives them.
fn install_below(folder: &str, inputs: &DetectInputs, probe: &Arc<dyn Probe>) -> Option<PathBuf> {
    let (start, worker) = (PathBuf::from(folder), Arc::clone(probe));
    let found = within(inputs.probe_timeout, move || search_below(&start, worker.as_ref())).flatten()?;
    match check(&found.to_string_lossy(), inputs, probe) {
        CheckResult::Install(root) => Some(root),
        CheckResult::Missing(_) | CheckResult::Unreachable => None,
    }
}

fn search_below(start: &Path, probe: &dyn Probe) -> Option<PathBuf> {
    let mut level = vec![start.to_path_buf()];
    let mut looked = 0;
    for _ in 0..SEARCH_DEPTH {
        if level.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for dir in &level {
            for child in probe.subdirectories(dir) {
                looked += 1;
                if looked > SEARCH_BUDGET {
                    return None;
                }
                if is_install_now(probe, &child) {
                    return Some(child);
                }
                next.push(child);
            }
        }
        level = next;
    }
    None
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::{Mutex, mpsc};

    use tempfile::TempDir;

    use super::*;
    use crate::probe::FsProbe;

    fn real() -> Arc<dyn Probe> {
        Arc::new(FsProbe)
    }

    fn make_install(root: &Path) {
        fs::create_dir_all(root.join("deffiles")).unwrap();
        fs::create_dir_all(root.join("source_data")).unwrap();
    }

    fn text(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    /// A temp folder whose path is already normalised (no `..`, no short names) so comparisons are plain.
    fn tmp() -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = normalize(&text(dir.path())).unwrap();
        (dir, path)
    }

    #[test]
    fn an_install_needs_deffiles_and_source_data() {
        let (_guard, tmp) = tmp();
        let inputs = DetectInputs::default();
        fs::create_dir_all(tmp.join("deffiles")).unwrap();
        assert_eq!(check(&text(&tmp), &inputs, &real()), CheckResult::Missing(vec!["source_data"]));
        fs::create_dir_all(tmp.join("source_data")).unwrap();
        assert_eq!(check(&text(&tmp), &inputs, &real()), CheckResult::Install(tmp.clone()));
    }

    #[test]
    fn check_names_what_is_missing_in_order_and_normalises_the_path() {
        let (_guard, tmp) = tmp();
        let inputs = DetectInputs::default();
        let empty = tmp.join("empty");
        fs::create_dir_all(&empty).unwrap();
        let padded = format!("  {}{}  ", text(&empty), std::path::MAIN_SEPARATOR);
        assert_eq!(check(&padded, &inputs, &real()), CheckResult::Missing(vec!["deffiles", "source_data"]));
        assert_eq!(check("   ", &inputs, &real()), CheckResult::Missing(vec!["deffiles", "source_data"]));
    }

    #[test]
    fn check_finds_the_install_from_a_folder_one_or_two_levels_inside_it() {
        let (_guard, tmp) = tmp();
        let inputs = DetectInputs::default();
        make_install(&tmp);
        let deep = tmp.join("source_data").join("blak").join("x");
        fs::create_dir_all(&deep).unwrap();
        fs::create_dir_all(tmp.join("bin")).unwrap();
        assert_eq!(check(&text(&tmp.join("bin")), &inputs, &real()), CheckResult::Install(tmp.clone()));
        assert_eq!(
            check(&text(&tmp.join("source_data").join("blak")), &inputs, &real()),
            CheckResult::Install(tmp.clone())
        );
        // Three levels in is one too many; the gaps are those of the folder given.
        assert_eq!(check(&text(&deep), &inputs, &real()), CheckResult::Missing(vec!["deffiles", "source_data"]));
    }

    #[test]
    fn the_order_is_env_then_remembered_then_tools_path_then_steam() {
        let (_guard, tmp) = tmp();
        let (env_root, remembered, tools) = (tmp.join("env"), tmp.join("remembered"), tmp.join("tools"));
        let steam_root = tmp.join("steam");
        let steam_install = steam_root.join("steamapps").join("common").join(STEAM_FOLDER_NAME);
        for root in [&env_root, &remembered, &tools, &steam_install] {
            make_install(root);
        }
        fs::create_dir_all(tools.join("bin")).unwrap();
        let mut inputs = DetectInputs {
            apex_bo3_root: Some(text(&env_root)),
            ta_tools_path: Some(text(&tools.join("bin"))),
            registry: SteamRegistry { user_steam_path: Some(text(&steam_root)), machine_install_path: None },
            ..DetectInputs::default()
        };
        let remembered_text = text(&remembered);
        let root = |i: &DetectInputs, r: Option<&str>| {
            GameEnvironment::detect(i, r, &real()).bo3_root().map(Path::to_path_buf)
        };

        assert_eq!(root(&inputs, Some(&remembered_text)), Some(env_root.clone()));
        // A wrong APEX_BO3_ROOT finds nothing (fixed from 0.4.4, which fell through to the next candidate).
        inputs.apex_bo3_root = Some(text(&tmp.join("gone")));
        assert_eq!(root(&inputs, Some(&remembered_text)), None);
        inputs.apex_bo3_root = None;
        assert_eq!(root(&inputs, Some(&remembered_text)), Some(remembered.clone()));
        assert_eq!(root(&inputs, Some(&text(&tmp.join("gone-too")))), Some(tools.clone()));
        inputs.ta_tools_path = None;
        assert_eq!(root(&inputs, None), Some(steam_install.clone()));
        inputs.registry = SteamRegistry::default();
        assert_eq!(root(&inputs, None), None);
    }

    #[test]
    fn tools_path_walks_up_three_parents_and_no_further() {
        let (_guard, tmp) = tmp();
        make_install(&tmp);
        let deep = tmp.join("a").join("b").join("c").join("d");
        fs::create_dir_all(&deep).unwrap();
        let from = |dir: &Path| {
            let inputs = DetectInputs { ta_tools_path: Some(text(dir)), ..DetectInputs::default() };
            GameEnvironment::detect(&inputs, None, &real()).bo3_root().map(Path::to_path_buf)
        };
        assert_eq!(from(&tmp.join("a").join("b").join("c")), Some(tmp.clone()));
        assert_eq!(from(&deep), None);
    }

    #[test]
    fn simulate_no_install_skips_env_tools_and_steam_but_keeps_the_remembered_root() {
        let (_guard, tmp) = tmp();
        let (env_root, remembered) = (tmp.join("env"), tmp.join("remembered"));
        make_install(&env_root);
        make_install(&remembered);
        let inputs = DetectInputs {
            apex_bo3_root: Some(text(&env_root)),
            ta_tools_path: Some(text(&env_root)),
            simulate_no_install: true,
            ..DetectInputs::default()
        };
        assert!(!GameEnvironment::detect(&inputs, None, &real()).is_available());
        let env = GameEnvironment::detect(&inputs, Some(&text(&remembered)), &real());
        assert_eq!(env.bo3_root(), Some(remembered.as_path()));
    }

    #[test]
    fn force_mock_wins_over_everything() {
        let (_guard, tmp) = tmp();
        make_install(&tmp);
        let inputs = DetectInputs { apex_bo3_root: Some(text(&tmp)), force_mock: true, ..DetectInputs::default() };
        let env = GameEnvironment::detect(&inputs, Some(&text(&tmp)), &real());
        assert!(!env.is_available());
        assert_eq!(env.bo3_root(), None);
        assert_eq!(env.source_data_dir(), None);
    }

    #[test]
    fn the_install_exposes_its_standard_folders() {
        let (_guard, tmp) = tmp();
        make_install(&tmp);
        let env = GameEnvironment::detect(&DetectInputs::default(), Some(&text(&tmp)), &real());
        assert_eq!(env.deffiles_dir(), Some(tmp.join("deffiles")));
        assert_eq!(env.source_data_dir(), Some(tmp.join("source_data")));
        assert_eq!(env.model_export_dir(), Some(tmp.join("model_export")));
        assert_eq!(env.xanim_export_dir(), Some(tmp.join("xanim_export")));
    }

    #[test]
    fn steam_libraries_come_from_the_hkcu_value_then_hklm_then_the_vdf() {
        let (_guard, tmp) = tmp();
        let (user, machine, other) = (tmp.join("user"), tmp.join("machine"), tmp.join("other"));
        let common = |lib: &Path| lib.join("steamapps").join("common").join(STEAM_FOLDER_NAME);
        fs::create_dir_all(&user).unwrap();
        fs::create_dir_all(&machine).unwrap();
        make_install(&common(&machine));
        make_install(&common(&other));
        let detect = |registry: SteamRegistry| {
            let inputs = DetectInputs { registry, ..DetectInputs::default() };
            GameEnvironment::detect(&inputs, None, &real()).bo3_root().map(Path::to_path_buf)
        };
        // HKCU names a folder that doesn't exist: HKLM is used instead.
        let gone = Some(text(&tmp.join("gone")));
        let registry = SteamRegistry { user_steam_path: gone.clone(), machine_install_path: Some(text(&machine)) };
        assert_eq!(detect(registry), Some(common(&machine)));
        // HKCU exists but has no install, and lists a library in the new format (forward slashes, as Steam writes).
        fs::create_dir_all(user.join("steamapps")).unwrap();
        let vdf = format!(
            "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
            text(&other).replace('\\', "\\\\")
        );
        fs::write(user.join("steamapps").join("libraryfolders.vdf"), vdf).unwrap();
        let registry = SteamRegistry {
            user_steam_path: Some(text(&user).replace('\\', "/")),
            machine_install_path: Some(text(&machine)),
        };
        assert_eq!(detect(registry), Some(common(&other)));
        // The old format.
        let old = format!("\"LibraryFolders\"\n{{\n\t\"1\"\t\t\"{}\"\n}}\n", text(&other).replace('\\', "\\\\"));
        fs::write(user.join("steamapps").join("libraryfolders.vdf"), old).unwrap();
        let registry = SteamRegistry { user_steam_path: Some(text(&user)), machine_install_path: None };
        assert_eq!(detect(registry), Some(common(&other)));
        assert_eq!(detect(SteamRegistry::default()), None);
        assert_eq!(detect(SteamRegistry { user_steam_path: gone, machine_install_path: None }), None);
    }

    /// A probe where everything under one folder never answers (until the test ends); the rest of the disk is empty.
    struct Hung {
        hang_on: PathBuf,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl Probe for Hung {
        fn is_dir(&self, path: &Path) -> bool {
            if path.starts_with(&self.hang_on) {
                // Parks until the test ends and the sender is dropped: a drive that never answers.
                let _ = self.release.lock().map(|rx| rx.recv());
                return false;
            }
            false
        }
        fn subdirectories(&self, _: &Path) -> Vec<PathBuf> {
            Vec::new()
        }
        fn read_to_string(&self, _: &Path) -> Option<String> {
            None
        }
    }

    #[test]
    fn a_folder_that_never_answers_is_missing_within_the_timeout() {
        let (_guard, tmp) = tmp();
        make_install(&tmp);
        let (hold, release) = mpsc::channel();
        let hung: Arc<dyn Probe> = Arc::new(Hung { hang_on: PathBuf::from(r"Z:\dead"), release: Mutex::new(release) });
        let inputs = DetectInputs {
            apex_bo3_root: Some(r"Z:\dead\bo3".to_owned()),
            probe_timeout: Duration::from_millis(100),
            ..DetectInputs::default()
        };
        // The dead override and the dead remembered root are both given up on within the timeout each.
        let started = std::time::Instant::now();
        let env = GameEnvironment::detect(&inputs, Some(r"Z:\dead\remembered"), &hung);
        assert!(!env.is_available());
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(check(r"Z:\dead\x", &inputs, &hung), CheckResult::Unreachable);
        assert_eq!(
            locate(r"Z:\dead\x", &inputs, &hung).unwrap_err().to_string(),
            "Apex couldn't reach x. Check the drive is connected, or choose another folder."
        );
        drop(hold);
    }

    #[test]
    fn locate_accepts_the_install_a_folder_inside_it_and_a_folder_holding_it() {
        let (_guard, tmp) = tmp();
        let inputs = DetectInputs::default();
        let install = tmp.join("SteamLibrary").join("steamapps").join("common").join(STEAM_FOLDER_NAME);
        make_install(&install);
        fs::create_dir_all(install.join("bin")).unwrap();
        for picked in [&install, &install.join("bin"), &tmp.join("SteamLibrary")] {
            let env = locate(&text(picked), &inputs, &real()).unwrap();
            assert_eq!(env.bo3_root(), Some(install.as_path()), "picked {picked:?}");
        }
    }

    #[test]
    fn locate_gives_the_two_error_messages() {
        let (_guard, tmp) = tmp();
        let inputs = DetectInputs::default();
        fs::create_dir_all(tmp.join("Games")).unwrap();
        let games = text(&tmp.join("Games"));
        let err = locate(&format!("{games}{}", std::path::MAIN_SEPARATOR), &inputs, &real()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "No deffiles or source_data folder in Games. Choose the Black Ops III folder the mod tools are installed in."
        );
        fs::create_dir_all(tmp.join("Games").join("deffiles")).unwrap();
        let err = locate(&games, &inputs, &real()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "No source_data folder in Games. Choose the Black Ops III folder the mod tools are installed in."
        );
    }

    #[test]
    fn locate_searches_three_levels_down_and_at_most_400_folders() {
        let (_guard, tmp) = tmp();
        let inputs = DetectInputs::default();
        let four_down = tmp.join("a").join("b").join("c").join("install");
        make_install(&four_down);
        // The install is the 4th level below the picked folder: out of reach.
        assert!(matches!(locate(&text(&tmp), &inputs, &real()), Err(LocateError::NotAnInstall { .. })));
        assert!(locate(&text(&tmp.join("a")), &inputs, &real()).is_ok());

        let (_other, crowded) = self::tmp();
        for i in 0..401 {
            fs::create_dir_all(crowded.join(format!("d{i:03}"))).unwrap();
        }
        make_install(&crowded.join("zzz"));
        assert!(matches!(locate(&text(&crowded), &inputs, &real()), Err(LocateError::NotAnInstall { .. })));
    }

    #[test]
    fn a_located_root_is_still_overridden_by_apex_bo3_root() {
        let (_guard, tmp) = tmp();
        let (env_root, picked) = (tmp.join("env"), tmp.join("picked"));
        make_install(&env_root);
        make_install(&picked);
        let inputs = DetectInputs { apex_bo3_root: Some(text(&env_root)), ..DetectInputs::default() };
        let env = locate(&text(&picked), &inputs, &real()).unwrap();
        assert_eq!(env.bo3_root(), Some(env_root.as_path()));
    }

    #[test]
    fn locate_under_force_mock_cannot_read_the_folder() {
        let (_guard, tmp) = tmp();
        make_install(&tmp);
        let inputs = DetectInputs { force_mock: true, ..DetectInputs::default() };
        assert_eq!(locate(&text(&tmp), &inputs, &real()), Err(LocateError::Unreadable));
        assert_eq!(
            LocateError::Unreadable.to_string(),
            "Apex couldn't read that folder. Choose the Black Ops III folder the mod tools are installed in."
        );
    }

    #[test]
    fn display_name_is_the_last_part_or_the_whole_path() {
        assert_eq!(display_name(r"D:\Games\BO3\"), "BO3");
        assert_eq!(display_name("D:/Games/BO3"), "BO3");
        assert_eq!(display_name(r"D:\"), r"D:\");
    }
}

#[cfg(test)]
mod fix_tests {
    use super::*;

    #[test]
    fn ap_boot_fix_a_wrong_apex_bo3_root_finds_no_install() {
        let dir = std::env::temp_dir().join(format!("apex-fix-root-{}", std::process::id()));
        let real = dir.join("real");
        std::fs::create_dir_all(real.join("deffiles")).unwrap();
        std::fs::create_dir_all(real.join("source_data")).unwrap();
        let inputs = DetectInputs {
            apex_bo3_root: Some(dir.join("typo").to_string_lossy().into_owned()),
            ta_tools_path: Some(real.to_string_lossy().into_owned()),
            ..DetectInputs::default()
        };
        let probe: Arc<dyn Probe> = Arc::new(crate::probe::FsProbe);
        assert_eq!(GameEnvironment::detect(&inputs, None, &probe).bo3_root(), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
