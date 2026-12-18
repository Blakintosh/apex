//! How every BO3 Mod Tools product names an install: its canonical path and the hash of it that names its folders
//! under `%LOCALAPPDATA%\BO3ModTools\` (`stock\<hash>\stock.db`). Matches stocklib (`src\db.rs`), Dragon and
//! Blackbird (C# `InstallPath`).

use std::path::{Path, PathBuf};

/// The environment variable that points at stocklib.exe (or the folder holding it).
pub const PATH_VARIABLE: &str = "STOCKLIB_PATH";
/// The environment variable that replaces the `stock` folder under `BO3ModTools`.
pub const STOCK_DIR_VARIABLE: &str = "BO3MODTOOLS_STOCK_DIR";

/// The environment the library reads, once, into plain values: everything else takes paths as arguments, so a test
/// builds one of these by hand and never touches the machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StockEnv {
    /// `STOCKLIB_PATH`: a stocklib.exe, or the folder holding it.
    pub stocklib_path: Option<String>,
    /// `BO3MODTOOLS_STOCK_DIR`: replaces `%LOCALAPPDATA%\BO3ModTools\stock`.
    pub stock_dir: Option<PathBuf>,
    /// `%LOCALAPPDATA%`: wins over the shell folder, as it does for the Rust tools, so a process pointed at a temp
    /// LOCALAPPDATA reads and writes nothing real.
    pub local_app_data: Option<PathBuf>,
}

impl StockEnv {
    /// Reads the process environment.
    pub fn from_system() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
        Self {
            stocklib_path: var(PATH_VARIABLE).map(|v| v.to_string_lossy().into_owned()),
            stock_dir: var(STOCK_DIR_VARIABLE).map(PathBuf::from),
            local_app_data: var("LOCALAPPDATA").map(PathBuf::from),
        }
    }

    /// `%LOCALAPPDATA%\BO3ModTools`; None when the machine has no LOCALAPPDATA (C# asked the shell folder then).
    pub fn mod_tools_data(&self) -> Option<PathBuf> {
        self.local_app_data.as_ref().map(|p| p.join("BO3ModTools"))
    }

    /// The stock folder when `BO3MODTOOLS_STOCK_DIR` isn't set: `%LOCALAPPDATA%\BO3ModTools\stock` in a release build
    /// (shared with Dragon, Blackbird and stocklib); `%LOCALAPPDATA%\Apex-dev\stock` in any other, so a development
    /// run never writes the real indexes.
    pub fn default_stock_root(&self, dev_build: bool) -> Option<PathBuf> {
        if dev_build {
            self.local_app_data.as_ref().map(|p| p.join("Apex-dev").join("stock"))
        } else {
            self.mod_tools_data().map(|p| p.join("stock"))
        }
    }

    /// The default database of an install: `%LOCALAPPDATA%\BO3ModTools\stock\<install hash>\stock.db` (the stock
    /// folder is `BO3MODTOOLS_STOCK_DIR` when set). `canonical` is [`canonical`] of the install.
    pub fn default_db_path(&self, canonical: &str) -> Option<PathBuf> {
        let root = match &self.stock_dir {
            Some(dir) => dir.clone(),
            None => self.default_stock_root(cfg!(debug_assertions))?,
        };
        Some(root.join(hash_canonical(canonical)).join("stock.db"))
    }
}

/// FNV-1a 64 (16 hex digits) of the install's canonical path ([`canonical`]), lower-cased, forward slashes as
/// backslashes, without a trailing backslash, so a junction, a `subst` drive or an 8.3 name reaches the same folders as
/// the real path.
pub fn install_hash(install: &Path) -> String {
    hash_canonical(&canonical(install))
}

/// The hash of a path that is already canonical (no file system access).
pub fn hash_canonical(canonical: &str) -> String {
    let text = canonical.to_lowercase().replace('/', "\\");
    let text = text.trim_end_matches('\\');
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The install path as stocklib and Dragon store and hash it (Rust `std::fs::canonicalize`): the final path Windows
/// resolves the folder to (junctions and symbolic links followed, 8.3 names expanded, the real case), without the
/// `\\?\` prefix. A folder that can't be resolved (missing, no access) is used as given, made absolute, like Dragon
/// and Blackbird do.
pub fn canonical(install: &Path) -> String {
    let full = std::path::absolute(install).unwrap_or_else(|_| install.to_path_buf());
    let resolved = std::fs::canonicalize(&full).unwrap_or(full);
    let text = resolved.to_string_lossy().into_owned();
    text.strip_prefix(r"\\?\").map_or(text.clone(), str::to_owned)
}
