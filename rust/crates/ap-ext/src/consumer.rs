//! Whether the tool that consumes an extension's values is installed (`consumer`; C# `ExtensionConsumerProbe`,
//! AP-EXT-08): a file in the BO3 install that carries a marker text while the tool is there. While it isn't, the
//! manifest's `notice` says so; once it is, the notice goes. Apex only reads the file, once per change to it (size and
//! write time), and knows nothing of the tool.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use crate::loader::{is_link, resolve_in};
use crate::manifest::{Consumer, Manifest};

/// A file this large isn't read (the notice stays).
pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// The longest marker text a manifest may name.
pub const MAX_TEXT_LENGTH: usize = 200;

/// What the probe learned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumerState {
    /// Nothing: no install to look in, or a file the probe won't read (too large, a link).
    Unknown,
    /// The marker isn't there (no file, or a file without it).
    Missing,
    Present,
}

/// What was read of a file: its size and write time then, and what it said.
type Seen = (u64, Option<SystemTime>, ConsumerState);

/// The probe and what it read, by file and marker, until the file changes. One per app.
#[derive(Debug, Default)]
pub struct ConsumerProbe {
    cache: Mutex<HashMap<(PathBuf, String), Seen>>,
}

impl ConsumerProbe {
    pub fn new() -> Self {
        Self::default()
    }

    /// The line the editor shows under the extension's header for this install: the manifest's notice, unless its
    /// consumer is installed.
    pub fn notice_for<'m>(&self, manifest: &'m Manifest, bo3_root: Option<&Path>) -> Option<&'m str> {
        match &manifest.consumer {
            Some(c) if self.evaluate(c, bo3_root) == ConsumerState::Present => None,
            _ => manifest.notice.as_deref(),
        }
    }

    pub fn evaluate(&self, consumer: &Consumer, bo3_root: Option<&Path>) -> ConsumerState {
        let Some(root) = bo3_root.filter(|r| !r.as_os_str().is_empty() && r.is_dir()) else {
            return ConsumerState::Unknown;
        };
        let Ok(root) = std::path::absolute(root) else { return ConsumerState::Unknown };
        if let Some(path) = consumer.alternate_file.as_deref().and_then(|name| resolve_in(&root, name))
            && path.is_file() && !is_link(&path).unwrap_or(true)
        {
            return ConsumerState::Present;
        }
        let Some(path) = resolve_in(&root, &consumer.file) else { return ConsumerState::Unknown };
        let meta = match std::fs::metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ConsumerState::Missing,
            Err(_) => return ConsumerState::Unknown,
        };
        if !meta.is_file() {
            return ConsumerState::Missing;
        }
        if meta.len() > MAX_FILE_BYTES || is_link(&path).unwrap_or(true) {
            return ConsumerState::Unknown;
        }
        let modified = meta.modified().ok();
        let key = (path, consumer.contains.clone());
        if let Ok(cache) = self.cache.lock()
            && let Some(&(len, time, state)) = cache.get(&key)
            && len == meta.len()
            && time == modified
        {
            return state;
        }
        let Ok(bytes) = std::fs::read(&key.0) else { return ConsumerState::Unknown };
        let marker = consumer.contains.as_bytes();
        let found = !marker.is_empty() && bytes.windows(marker.len()).any(|w| w == marker);
        let state = if found { ConsumerState::Present } else { ConsumerState::Missing };
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(key, (meta.len(), modified, state));
        }
        state
    }

    /// Forgets what was read.
    pub fn reset(&self) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.clear();
        }
    }
}
