//! Where Apex keeps its per-user files, and whether it keeps any. The environment is read once, in
//! [`DataEnv::from_system`]; everything after takes the value as a parameter, so tests and the app decide the folders
//! without touching `%APPDATA%\Apex`.

use std::path::{Path, PathBuf};

/// Keeps the per-user files in this folder instead (new in the port): `ui.json` directly in it, the machine-local
/// files in its `local` subfolder, and the Mod Tools registry in its `BO3ModTools`. It is kept even in mock or
/// no-persist runs, so development and tests never read or write the real `%APPDATA%\Apex`.
pub const DATA_DIR_VARIABLE: &str = "APEX_DATA_DIR";
/// 0.4.4's harness override, which keeps `ui.json` and the machine-local files in the one folder it names.
pub const SETTINGS_DIR_VARIABLE: &str = "APEX_SETTINGS_DIR";
/// Mock data (`--mock`) is not persisted: nothing read, nothing written.
pub const FORCE_MOCK_VARIABLE: &str = "APEX_FORCE_MOCK";
/// Set to `1`, the real-install perf gates neither read nor overwrite the user's file.
pub const NO_PERSIST_VARIABLE: &str = "APEX_NO_PERSIST";

static MOCK_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `--mock` was on the command line (any case): from here on this process counts as `APEX_FORCE_MOCK=1` for every
/// reader of the environment in Apex (settings, the session journal, install detection). The C# sets the variable
/// itself; this does the same without writing to the environment.
pub fn request_mock() {
    MOCK_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Whether `args` (the command line after the program name) ask for sample data.
#[must_use]
pub fn args_ask_for_mock<S: AsRef<str>>(args: impl IntoIterator<Item = S>) -> bool {
    args.into_iter().any(|a| a.as_ref().eq_ignore_ascii_case("--mock"))
}

/// Whether this process runs on sample data: `APEX_FORCE_MOCK=1`, or [`request_mock`] was called.
#[must_use]
pub fn mock_forced() -> bool {
    MOCK_REQUESTED.load(std::sync::atomic::Ordering::SeqCst) || std::env::var(FORCE_MOCK_VARIABLE).is_ok_and(|v| v == "1")
}

/// The per-user folder name of a release build.
pub const RELEASE_FOLDER: &str = "Apex";
/// The per-user folder name of every other build (debug, tests, Chase): `%APPDATA%\Apex-dev`, `%LOCALAPPDATA%\Apex-dev`.
/// A development build that runs without the `APEX_*` overrides must never write the user's real settings, session or
/// backups.
pub const DEV_FOLDER: &str = "Apex-dev";

/// The folder name for a build kind.
#[must_use]
pub const fn folder_name(release: bool) -> &'static str {
    if release { RELEASE_FOLDER } else { DEV_FOLDER }
}

/// The folder name of this build: `Apex` for a release build, `Apex-dev` for anything with debug assertions.
pub const APP_FOLDER: &str = folder_name(!cfg!(debug_assertions));

/// Whether this build keeps its files in the real `Apex` folders.
#[must_use]
pub const fn is_release_build() -> bool {
    !cfg!(debug_assertions)
}

/// The settings file's name.
pub const FILE_NAME: &str = "ui.json";

/// What decides where Apex's per-user files live, read from the machine once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DataEnv {
    /// `APEX_DATA_DIR`, when set and not empty.
    pub data_dir: Option<PathBuf>,
    /// `APEX_SETTINGS_DIR`, when set and not empty.
    pub settings_dir: Option<PathBuf>,
    /// `APEX_FORCE_MOCK` is `1`.
    pub force_mock: bool,
    /// `APEX_NO_PERSIST` is `1`.
    pub no_persist: bool,
    /// The roaming application data folder (`%APPDATA%`).
    pub app_data: Option<PathBuf>,
    /// The local application data folder (`%LOCALAPPDATA%`).
    pub local_app_data: Option<PathBuf>,
}

/// The two folders Apex's per-user files go in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataFolders {
    /// Roams with the user: `ui.json`, extensions. `%APPDATA%\Apex`.
    pub roaming: PathBuf,
    /// Stays on this machine and must not be supplied by anything unpacked into the roaming folder (module consent).
    /// `%LOCALAPPDATA%\Apex`.
    pub local: PathBuf,
}

impl DataFolders {
    /// `ui.json`.
    #[must_use]
    pub fn settings_file(&self) -> PathBuf {
        self.roaming.join(FILE_NAME)
    }
}

impl DataEnv {
    /// Reads the process environment. The only place in the settings code that does.
    #[must_use]
    pub fn from_system() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
        let flag = |name: &str| std::env::var(name).is_ok_and(|v| v == "1");
        Self {
            data_dir: var(DATA_DIR_VARIABLE).map(PathBuf::from),
            settings_dir: var(SETTINGS_DIR_VARIABLE).map(PathBuf::from),
            force_mock: mock_forced(),
            no_persist: flag(NO_PERSIST_VARIABLE),
            app_data: var("APPDATA").map(PathBuf::from),
            local_app_data: var("LOCALAPPDATA").map(PathBuf::from),
        }
    }

    /// The folders to keep files in, or `None` for a run that keeps none (mock data, or `APEX_NO_PERSIST=1`, with no
    /// override naming a folder; or no application data folder at all). `APEX_SETTINGS_DIR` wins over
    /// `APEX_DATA_DIR`, as 0.4.4's harness variable did.
    #[must_use]
    pub fn folders(&self) -> Option<DataFolders> {
        self.folders_named(APP_FOLDER)
    }

    /// [`DataEnv::folders`] with the default folders named `app_folder` (`Apex` or `Apex-dev`, see [`folder_name`]).
    #[must_use]
    pub fn folders_named(&self, app_folder: &str) -> Option<DataFolders> {
        if let Some(dir) = &self.settings_dir {
            return Some(DataFolders { roaming: dir.clone(), local: dir.clone() });
        }
        if let Some(dir) = &self.data_dir {
            return Some(DataFolders { roaming: dir.clone(), local: dir.join("local") });
        }
        if self.force_mock || self.no_persist {
            return None;
        }
        Some(DataFolders {
            roaming: self.app_data.as_deref()?.join(app_folder),
            local: self.local_app_data.as_deref()?.join(app_folder),
        })
    }

    /// The status-bar note of a non-release build (`None` for a release build): where its settings live, so a
    /// development build is never mistaken for the real app. With no override that is `%LOCALAPPDATA%\Apex-dev`.
    #[must_use]
    pub fn dev_build_note(&self) -> Option<String> {
        self.dev_build_note_for(is_release_build())
    }

    /// [`DataEnv::dev_build_note`] for a given build kind.
    #[must_use]
    pub fn dev_build_note_for(&self, release: bool) -> Option<String> {
        if release {
            return None;
        }
        let place = match self.settings_dir.as_ref().or(self.data_dir.as_ref()) {
            Some(dir) => dir.display().to_string(),
            None => format!("%LOCALAPPDATA%\\{DEV_FOLDER}"),
        };
        Some(format!("Dev build: settings in {place}"))
    }

    /// The folder the Mod Tools registry and stock index live in (`BO3ModTools`): `APEX_DATA_DIR` keeps it inside
    /// itself, so a development run never reads or writes the real one; otherwise `%LOCALAPPDATA%\BO3ModTools`.
    #[must_use]
    pub fn mod_tools_data(&self) -> Option<PathBuf> {
        match (&self.data_dir, &self.local_app_data) {
            (Some(dir), _) => Some(dir.join("BO3ModTools")),
            (None, Some(local)) => Some(local.join("BO3ModTools")),
            (None, None) => None,
        }
    }
}

/// `<path><suffix>`, e.g. `ui.json.bak`.
pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}
