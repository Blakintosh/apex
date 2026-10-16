//! The file work of loading a module, off the UI thread (C# `SimulatorHost.Hash`, `OpenHeld`): hash the file whole
//! (refusing one that needs a DLL Windows doesn't supply), and hold it and its folder so what loads is what was hashed.

use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use ap_gdf::ci::eq_ignore_case;
use sha2::{Digest, Sha256};

use super::image::WindowsDlls;
use crate::ffi;
use crate::manifest::SimulatorModuleRef;

/// Far larger than a simulator should be: a bigger file isn't hashed or loaded.
pub const MAX_MODULE_BYTES: u64 = 64 << 20;

/// The file as it was hashed: what the question names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hashed {
    pub sha256: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// Hash a module file.
pub struct HashJob {
    pub(super) module: SimulatorModuleRef,
    pub(super) windows: Arc<WindowsDlls>,
}

impl HashJob {
    /// The file's SHA-256 (lower-case hex), size and write time, or why it can't be used: unreadable, too large, or
    /// needing DLLs other than Windows' own, so the user is never asked about a module that would be refused.
    pub fn run(&self) -> Result<Hashed, String> {
        let mut file = std::fs::File::open(&self.module.full_path).map_err(|e| read_error(&e))?;
        let (sha256, size) = examine(&mut file, &self.windows)?;
        let modified = file.metadata().ok().and_then(|m| m.modified().ok());
        Ok(Hashed { sha256, size, modified })
    }
}

fn read_error(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        "isn't there".to_owned()
    } else {
        "couldn't be read (another program may have it, or access was refused)".to_owned()
    }
}

/// Read whole (at most 64 MB): the bytes hashed are the bytes whose imports are checked.
fn examine(file: &mut std::fs::File, windows: &WindowsDlls) -> Result<(String, u64), String> {
    let size = file.metadata().map_err(|e| read_error(&e))?.len();
    if size > MAX_MODULE_BYTES {
        return Err("is larger than 64 MB".to_owned());
    }
    let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    file.read_to_end(&mut bytes).map_err(|e| read_error(&e))?;
    if let Some(problem) = windows.problem(&bytes) {
        return Err(problem);
    }
    let digest = Sha256::digest(&bytes);
    Ok((digest.iter().map(|b| format!("{b:02x}")).collect(), bytes.len() as u64))
}

/// The module file and its extension's folder, held so no one can change, rename or delete them until the load.
pub struct Held {
    _file: std::fs::File,
    _folder: std::fs::File,
    pub sha256: String,
    /// The held file's own path, links resolved: a link retargeted since it was opened can't change what loads.
    pub final_path: PathBuf,
}

/// Open and hold a module file and its folder, and hash it again while held.
pub struct OpenJob {
    pub(super) module: SimulatorModuleRef,
    pub(super) windows: Arc<WindowsDlls>,
}

impl OpenJob {
    /// The file held, its hash while held, and where it really is, which must be inside the folder where the manifest
    /// says.
    #[cfg(windows)]
    pub fn run(&self) -> Result<Held, String> {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_READ_ATTRIBUTES: u32 = 0x80;
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_WRITE: u32 = 2;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let m = &self.module;
        let folder = std::fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&m.folder)
            .map_err(|_| "couldn't be opened (its extension's folder can't be read)".to_owned())?;
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&m.full_path)
            .map_err(|e| read_error(&e))?;
        let (sha256, _) = examine(&mut file, &self.windows)?;
        let (Some(final_path), Some(folder_final)) = (ffi::final_path(&file), ffi::final_path(&folder)) else {
            return Err("couldn't be located on disk".to_owned());
        };
        let relative = m.full_path.strip_prefix(&m.folder).unwrap_or(&m.full_path);
        let expected = folder_final.join(relative);
        if !eq_ignore_case(&final_path.to_string_lossy(), &expected.to_string_lossy()) {
            return Err("isn't where its extension's folder says (a link points elsewhere)".to_owned());
        }
        Ok(Held { _file: file, _folder: folder, sha256, final_path })
    }

    #[cfg(not(windows))]
    pub fn run(&self) -> Result<Held, String> {
        Err("couldn't be opened (preview modules are Windows DLLs)".to_owned())
    }
}

/// A Win32 load error in words.
pub fn describe(error: u32) -> String {
    match error {
        // ERROR_BAD_EXE_FORMAT, ERROR_EXE_MACHINE_TYPE_MISMATCH
        193 | 216 => "isn't a 64-bit Windows DLL (Apex is 64-bit)".to_owned(),
        // ERROR_MOD_NOT_FOUND for a file that exists: an API set it names isn't on this Windows
        126 => "needs a part of Windows this computer doesn't have".to_owned(),
        2 | 3 => "isn't there".to_owned(),
        // ERROR_DLL_INIT_FAILED
        1114 => "failed while starting up".to_owned(),
        5 | 32 => "couldn't be opened (another program may have it, or access was refused)".to_owned(),
        _ => format!("couldn't be loaded by Windows (error {error})"),
    }
}
