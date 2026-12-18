//! The settings writer: one thread owns `ui.json` (AP-SET-04, AP-SET-05, AP-SET-06). Snapshots arrive in sequence order,
//! coalesce while changes keep coming, and the newest is written [`DEBOUNCE`] after the last one. Shutdown flushes
//! synchronously. Every write is atomic and keeps the file it replaced as `ui.json.bak` (fixed from 0.4.4, whose
//! plain `File.WriteAllText` could leave a truncated file and kept no copy).

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::json::{parse, to_json};
use super::load::WritesBlocked;
use super::model::UiSettings;
use super::paths::with_suffix;

/// Every layout or preference change restarts a timer this long; the write happens when it runs out (AP-SET-04).
pub const DEBOUNCE: Duration = Duration::from_secs(1);

/// What happened to a snapshot, for whoever is listening (the status bar, tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteEvent {
    /// Snapshot `seq`, and every earlier one it replaced, is on disk.
    Written { seq: u64 },
    /// Writing snapshot `seq` failed. It stays pending, so the next flush or snapshot tries again.
    Failed { seq: u64, error: String },
}

/// Why a flush didn't leave the newest settings on disk.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SaveError {
    /// Writes are blocked for the session (see [`WritesBlocked`]).
    #[error("settings writes are blocked for {}", .0.path.display())]
    Blocked(WritesBlocked),
    /// The write failed.
    #[error("couldn't save settings: {0}")]
    Io(String),
    /// The writer thread is gone.
    #[error("the settings writer has stopped")]
    Stopped,
}

/// A name next to `path` no other write uses: `<path>.<unique>.tmp`.
fn temp_beside(path: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.subsec_nanos());
    with_suffix(path, &format!(".{:x}{:08x}{:x}.tmp", std::process::id(), nanos, NEXT.fetch_add(1, Ordering::Relaxed)))
}

/// Writes `contents` to `path` so neither a crash nor a power cut mid-write leaves a truncated file: the bytes go to a
/// unique temp file, are flushed to disk, then replace `path` in one rename. With `backup`, the file being replaced
/// is first copied there, but only when it is itself a good settings file, so `.bak` always holds the last good save
/// and a file someone damaged meanwhile never replaces it. A failed write removes its temp file.
pub fn write_atomic(path: &Path, contents: &[u8], backup: Option<&Path>) -> io::Result<()> {
    let temp = temp_beside(path);
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&temp)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        if let Some(backup) = backup
            && fs::read(path).is_ok_and(|bytes| parse(&String::from_utf8_lossy(&bytes)).is_ok())
        {
            // Copy, then rename over the old backup: there is always a complete `.bak`, and `path` is never missing.
            let staged = temp_beside(backup);
            let kept = fs::copy(path, &staged).and_then(|_| fs::rename(&staged, backup));
            if kept.is_err() {
                let _ = fs::remove_file(&staged);
            }
            kept?;
        }
        // On Windows this is MoveFileEx with MOVEFILE_REPLACE_EXISTING: one rename, so `path` is old or new, never
        // partial.
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

enum Command {
    Snapshot(u64, Arc<UiSettings>),
    Flush(Sender<Result<(), SaveError>>),
}

/// The handle to the writer thread. Dropping it writes anything pending and joins the thread (AP-SET-06).
pub struct SettingsWriter {
    /// The next sequence number and the channel, locked together so snapshots reach the actor in sequence order.
    sender: Mutex<(u64, Option<Sender<Command>>)>,
    thread: Option<JoinHandle<()>>,
    blocked: Option<WritesBlocked>,
}

impl SettingsWriter {
    /// Starts the writer for `path` (with its `.bak` beside it). `blocked` comes from the load: when set, nothing is
    /// ever written. `events` hears about each write.
    pub fn spawn(
        path: PathBuf,
        blocked: Option<WritesBlocked>,
        debounce: Duration,
        events: Option<Sender<WriteEvent>>,
    ) -> io::Result<Self> {
        let (sender, receiver) = mpsc::channel();
        let actor = Actor { path, blocked: blocked.clone(), debounce, events, pending: None, written: 0 };
        let thread =
            std::thread::Builder::new().name("ui-settings-writer".into()).spawn(move || actor.run(&receiver))?;
        Ok(Self { sender: Mutex::new((0, Some(sender))), thread: Some(thread), blocked })
    }

    /// Why nothing will be written this session, if that's so.
    #[must_use]
    pub fn writes_blocked(&self) -> Option<&WritesBlocked> {
        self.blocked.as_ref()
    }

    /// Queues a snapshot taken at the moment of the change; returns its sequence number. The write happens
    /// [`DEBOUNCE`] after the last snapshot, and only the newest is written, so an older, slower write can never land
    /// over a newer one.
    pub fn submit(&self, settings: Arc<UiSettings>) -> u64 {
        let mut guard = self.sender.lock().unwrap_or_else(PoisonError::into_inner);
        let (next, sender) = &mut *guard;
        *next += 1;
        if let Some(sender) = sender {
            // A send only fails once the actor has gone, and then flush reports `Stopped`.
            let _ = sender.send(Command::Snapshot(*next, settings));
        }
        *next
    }

    /// Writes the newest snapshot now, if it isn't on disk yet, and waits for it (window close, dispose).
    pub fn flush(&self) -> Result<(), SaveError> {
        let (reply, answer) = mpsc::channel();
        {
            let guard = self.sender.lock().unwrap_or_else(PoisonError::into_inner);
            let sender = guard.1.as_ref().ok_or(SaveError::Stopped)?;
            sender.send(Command::Flush(reply)).map_err(|_| SaveError::Stopped)?;
        }
        answer.recv().map_err(|_| SaveError::Stopped)?
    }

    /// A change that is written straight away, with no debounce: the install root from Locate..., Sync with Radiant,
    /// the stock helper path, the last clone target and soundalias file (AP-SET-05).
    pub fn save_now(&self, settings: Arc<UiSettings>) -> Result<(), SaveError> {
        self.submit(settings);
        self.flush()
    }
}

impl Drop for SettingsWriter {
    fn drop(&mut self) {
        // Closing the channel tells the actor to write what's pending and stop.
        self.sender.lock().unwrap_or_else(PoisonError::into_inner).1 = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Actor {
    path: PathBuf,
    blocked: Option<WritesBlocked>,
    debounce: Duration,
    events: Option<Sender<WriteEvent>>,
    /// The newest snapshot not yet on disk.
    pending: Option<(u64, Arc<UiSettings>)>,
    /// The newest sequence number on disk.
    written: u64,
}

impl Actor {
    fn run(mut self, commands: &Receiver<Command>) {
        let mut deadline: Option<Instant> = None;
        loop {
            let command = match deadline {
                Some(at) => match commands.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match commands.recv() {
                    Ok(command) => Some(command),
                    Err(_) => break,
                },
            };
            match command {
                None => {
                    deadline = None;
                    let _ = self.write_pending();
                }
                Some(Command::Snapshot(seq, settings)) => {
                    // Sequence numbers arrive in order; the check keeps an older snapshot from ever replacing a newer
                    // one regardless.
                    let newest = self.pending.as_ref().map_or(self.written, |(pending, _)| *pending);
                    if seq > newest {
                        self.pending = Some((seq, settings));
                    }
                    deadline = Some(Instant::now() + self.debounce);
                }
                Some(Command::Flush(reply)) => {
                    deadline = None;
                    let _ = reply.send(self.write_pending());
                }
            }
        }
        let _ = self.write_pending();
    }

    fn write_pending(&mut self) -> Result<(), SaveError> {
        if let Some(blocked) = &self.blocked {
            self.pending = None;
            return Err(SaveError::Blocked(blocked.clone()));
        }
        let Some((seq, settings)) = self.pending.take() else { return Ok(()) };
        match write_settings(&self.path, &settings) {
            Ok(()) => {
                self.written = seq;
                self.emit(WriteEvent::Written { seq });
                Ok(())
            }
            Err(error) => {
                let error = error.to_string();
                self.emit(WriteEvent::Failed { seq, error: error.clone() });
                self.pending = Some((seq, settings));
                Err(SaveError::Io(error))
            }
        }
    }

    fn emit(&self, event: WriteEvent) {
        if let Some(events) = &self.events {
            let _ = events.send(event);
        }
    }
}

fn write_settings(path: &Path, settings: &UiSettings) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    write_atomic(path, to_json(settings).as_bytes(), Some(&with_suffix(path, ".bak")))
}
