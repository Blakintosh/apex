//! The assets the game already ships (C# `Services/ShippedAssets.cs`, AP-DATA-41): the ones in the zones every map
//! loads. A reference to one links without any GDT defining it (`global_invisible`, the `$white` and `$black` images),
//! so it is no missing asset.
//!
//! Answered from the stock library's `stock.db` when there is one ([`ShipsIndex`], implemented by `ap-stock`). Without
//! it (no helper, no index yet) from `zone_source\all\assetlist\*.csv`: `type,name` per line, a shipped material under
//! its techset folder (`mc/global_invisible`; a GDT names it without the folder). The lists are read once per install
//! on a worker thread, which [`ShippedAssets::contains`] waits for the first time it is asked.
//!
//! One value per app, not the static 0.4.4 kept. A list file that can't be read is skipped and the rest still count
//! (fixed from 0.4.4, where one locked list ended the read and hid every shipped asset after it).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use crate::text::{cmp_ignore_case, fold_key};

/// The stock library's answer to "does the game ship this?".
pub trait ShipsIndex: Send + Sync {
    /// True when the game ships a `asset_type` named `name`.
    fn ships(&self, asset_type: &str, name: &str) -> bool;
}

/// The shipped assets the asset lists name: `type\0name` keys, ordinal ignoring case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShippedSet(HashSet<Vec<u16>>);

fn key(asset_type: &str, name: &str) -> Vec<u16> {
    fold_key(&format!("{asset_type}\0{name}"))
}

impl ShippedSet {
    /// Reads `zone_source\all\assetlist\*.csv` under the install. A missing folder, or lists that can't be read, give
    /// less: only the index then decides what exists.
    #[must_use]
    pub fn from_lists(bo3_root: &Path) -> Self {
        let mut set = HashSet::new();
        let dir = bo3_root.join("zone_source").join("all").join("assetlist");
        let Ok(entries) = fs::read_dir(dir) else { return Self(set) };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("csv")))
            .collect();
        files.sort_by(|a, b| cmp_ignore_case(&a.to_string_lossy(), &b.to_string_lossy()));
        for file in files {
            let Ok(bytes) = fs::read(&file) else { continue };
            let text = String::from_utf8_lossy(&bytes);
            // `File.ReadLines`: a line ends at CR, LF or CRLF; the byte order mark is skipped.
            for line in text.strip_prefix('\u{feff}').unwrap_or(&text).split(['\r', '\n']) {
                // A line with no comma, or one that starts with it, names nothing.
                let Some((asset_type, name)) = line.split_once(',').filter(|(before, _)| !before.is_empty()) else {
                    continue;
                };
                let asset_type = asset_type.trim();
                let mut name = name.trim();
                if asset_type.eq_ignore_ascii_case("material")
                    && let Some(slash) = name.find('/').filter(|&s| s > 0)
                {
                    name = &name[slash + 1..];
                }
                if !name.is_empty() {
                    set.insert(key(asset_type, name));
                }
            }
        }
        Self(set)
    }

    /// Whether the lists name a `asset_type` called `name`.
    #[must_use]
    pub fn contains(&self, asset_type: &str, name: &str) -> bool {
        self.0.contains(&key(asset_type, name))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A list read in the background; waiters block until it is there.
struct Load {
    set: Mutex<Option<Arc<ShippedSet>>>,
    ready: Condvar,
}

impl Load {
    fn start(root: PathBuf) -> Arc<Self> {
        let load = Arc::new(Self { set: Mutex::new(None), ready: Condvar::new() });
        let worker = Arc::clone(&load);
        let spawned = std::thread::Builder::new().name("shipped-assets".into()).spawn(move || {
            let set = Arc::new(ShippedSet::from_lists(&root));
            *worker.set.lock().unwrap_or_else(PoisonError::into_inner) = Some(set);
            worker.ready.notify_all();
        });
        if spawned.is_err() {
            // No thread to read on: answer as if there were no lists, rather than make every ask wait forever.
            *load.set.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(ShippedSet::default()));
        }
        load
    }

    fn wait(&self) -> Arc<ShippedSet> {
        let mut guard = self.set.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(set) = guard.as_ref() {
                return Arc::clone(set);
            }
            guard = self.ready.wait(guard).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

#[derive(Default)]
struct State {
    root: Option<PathBuf>,
    database: Option<Arc<dyn ShipsIndex>>,
    load: Option<Arc<Load>>,
}

/// What the game ships, for the install the app is on.
#[derive(Default)]
pub struct ShippedAssets {
    state: Mutex<State>,
}

impl ShippedAssets {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts using the install at `bo3_root` (`None`: no install, nothing ships). `database` is the stock library's
    /// index for it, when it exists and this Apex can read it (an index of another schema, or a damaged one, is no
    /// index: the lists answer). Asking again for the same install changes nothing once its lists are being read.
    pub fn use_install(&self, bo3_root: Option<&Path>, database: Option<Arc<dyn ShipsIndex>>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let same = match (&state.root, bo3_root) {
            (Some(a), Some(b)) => cmp_ignore_case(&a.to_string_lossy(), &b.to_string_lossy()).is_eq(),
            (None, None) => true,
            _ => false,
        };
        if same && state.load.is_some() {
            return;
        }
        state.root = bo3_root.map(Path::to_path_buf);
        state.database = database;
        state.load = match (&state.root, &state.database) {
            (Some(root), None) => Some(Load::start(root.clone())),
            _ => None,
        };
    }

    /// The stock library found or built its index: answer from it from now on. `None`: it is gone, and the lists
    /// answer.
    pub fn use_database(&self, database: Option<Arc<dyn ShipsIndex>>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.database = database;
        if state.database.is_none()
            && state.load.is_none()
            && let Some(root) = state.root.clone()
        {
            state.load = Some(Load::start(root));
        }
    }

    /// True when the game ships a `asset_type` named `name`. The first ask without an index waits for the lists.
    #[must_use]
    pub fn contains(&self, asset_type: &str, name: &str) -> bool {
        if name.is_empty() {
            return false;
        }
        let (database, load) = {
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            (state.database.clone(), state.load.clone())
        };
        if let Some(database) = database {
            return database.ships(asset_type, name);
        }
        load.is_some_and(|load| load.wait().contains(asset_type, name))
    }
}

#[cfg(test)]
mod tests;
