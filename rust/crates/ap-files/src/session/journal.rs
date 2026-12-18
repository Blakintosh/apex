//! The journal file (C# `SessionJournal`): append-only framed records, a reader that survives damage, and the one
//! background writer that keeps the disk off the UI thread.
//!
//! Each record is `magic · length · CRC-32 · UTF-8 JSON`, all numbers little-endian. A write torn by a crash or a
//! kill fails its length or checksum and is skipped; the reader then looks for the next magic, so one bad record never
//! hides the ones after it. Rewrites (compaction, discard) go to a temp file that replaces the journal in one move.
//!
//! Every write happens on one thread. Callers queue records and never wait on the disk, except [`SessionJournal::flush`]
//! at close and after a crash, where waiting is the point. The writer also owns the 250 ms rule: records queued with
//! [`SessionJournal::append_deferred`] wait for a deadline set by the first of them and are written together when it
//! passes, however many more arrive meanwhile.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::entry::{JournalEntry, OP_BYE, OP_SET, OP_TABS, OP_XSET};
use super::{CLOSE_FLUSH_TIMEOUT, COMPACT_ABOVE, CRASH_FLUSH_TIMEOUT, FILE_NAME, WRITE_DELAY};

// "AJ" + 0x5E 0xA7: 0xA7 never starts a UTF-8 sequence, so JSON text can't look like a frame start.
const MAGIC: u32 = 0xA75E_4A41;
const HEADER_SIZE: usize = 12;
/// The largest JSON payload a record may carry. The reader refuses anything longer.
pub const MAX_RECORD: usize = 64 * 1024 * 1024;
/// How long dropping a journal waits for its writer to finish.
const DROP_WAIT: Duration = Duration::from_secs(3);

#[cfg(windows)]
const FILE_SHARE_READ: u32 = 1;

/// Why a journal could not be opened for writing.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    /// Another Apex window on the same install holds the journal (a sharing violation).
    #[error("Another Apex window has this install's session open, so changes made here aren't kept after closing.")]
    InUse(#[source] io::Error),
    /// The folder or file could not be created, read or written.
    #[error("{0}")]
    Io(#[source] io::Error),
}

impl OpenError {
    /// The underlying error: the reason a window shows as the alert's detail.
    pub fn io_error(&self) -> &io::Error {
        match self {
            Self::InUse(e) | Self::Io(e) => e,
        }
    }
}

/// How a journal behaves; the defaults are Apex's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JournalOptions {
    /// How long after the first deferred record the writer writes (see [`SessionJournal::append_deferred`]).
    pub delay: Duration,
}

impl Default for JournalOptions {
    fn default() -> Self {
        Self { delay: WRITE_DELAY }
    }
}

/// What a journal file held.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadResult {
    /// Every intact record, in file order.
    pub entries: Vec<JournalEntry>,
    /// Runs of bytes that weren't an intact record (torn writes, corruption).
    pub damaged_regions: usize,
    /// Where the last intact record ends.
    pub valid_length: u64,
}

impl ReadResult {
    /// True when the previous run wrote its closing record (it didn't crash or get killed). An empty journal counts
    /// as clean.
    pub fn ended_cleanly(&self) -> bool {
        self.entries.last().is_none_or(|e| e.op == OP_BYE)
    }
}

/// Reads every intact record of `data`, skipping damage by looking for the next magic.
pub fn parse(data: &[u8]) -> ReadResult {
    let mut entries = Vec::new();
    let mut damaged = 0;
    let mut in_damage = false;
    let mut valid_end = 0usize;
    let mut pos = 0usize;
    while pos + HEADER_SIZE <= data.len() {
        if read_u32(data, pos) == MAGIC {
            let len = i32::from_le_bytes(read4(data, pos + 4));
            let crc = read_u32(data, pos + 8);
            if let Ok(len) = usize::try_from(len)
                && len <= MAX_RECORD
                && pos + HEADER_SIZE + len <= data.len()
            {
                let payload = &data[pos + HEADER_SIZE..pos + HEADER_SIZE + len];
                if crc32fast::hash(payload) == crc
                    && let Ok(entry) = JournalEntry::from_utf8(payload)
                {
                    entries.push(entry);
                    pos += HEADER_SIZE + len;
                    valid_end = pos;
                    in_damage = false;
                    continue;
                }
            }
        }
        if !in_damage {
            damaged += 1;
            in_damage = true;
        }
        // Resynchronise on the next frame start.
        pos = index_of_magic(data, pos + 1).unwrap_or(data.len());
    }
    if pos < data.len() && !in_damage && valid_end < data.len() {
        damaged += 1; // a tail too short to hold a header
    }
    ReadResult { entries, damaged_regions: damaged, valid_length: valid_end as u64 }
}

fn read4(data: &[u8], at: usize) -> [u8; 4] {
    let mut out = [0u8; 4];
    out.copy_from_slice(&data[at..at + 4]);
    out
}

fn read_u32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(read4(data, at))
}

fn index_of_magic(data: &[u8], from: usize) -> Option<usize> {
    let magic = MAGIC.to_le_bytes();
    data.get(from..)?.windows(4).position(|w| w == magic).map(|i| from + i)
}

/// One whole frame for `entry`, to be written in a single call so a frame is either intact or a detectable tear.
/// Refuses a payload the reader would refuse.
fn encode_frame(entry: &JournalEntry, max_payload: usize) -> io::Result<Vec<u8>> {
    let payload = entry.to_utf8();
    if payload.len() > max_payload {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("a {} record of {} bytes is over the {max_payload} byte limit", entry.op, payload.len()),
        ));
    }
    let len = i32::try_from(payload.len()).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let mut frame = Vec::with_capacity(HEADER_SIZE + payload.len());
    frame.extend_from_slice(&MAGIC.to_le_bytes());
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(&crc32fast::hash(&payload).to_le_bytes());
    frame.extend_from_slice(&payload);
    Ok(frame)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Opens the journal file for appending. On Windows the share mode is read-only: a second opener gets a sharing
/// violation instead of interleaving its records with ours.
fn open_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, FILE_SHARE_READ);
    options.open(path)
}

fn is_sharing_violation(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33))
}

type FailureHook = Arc<dyn Fn(&io::Error) + Send + Sync>;

#[derive(Default)]
struct Shared {
    length: AtomicU64,
    failures: AtomicUsize,
    last_error: Mutex<Option<Arc<io::Error>>>,
    on_failed: Mutex<Option<FailureHook>>,
}

enum Command {
    Append(Vec<JournalEntry>),
    Deferred(Vec<JournalEntry>),
    Rewrite(Vec<JournalEntry>),
    Barrier(Sender<()>),
}

/// An open journal: the file, and the thread that writes it. Dropping it finishes what was queued (waiting up to 3 s)
/// but does not write the closing `bye`; [`SessionJournal::close`] does.
pub struct SessionJournal {
    directory: PathBuf,
    path: PathBuf,
    shared: Arc<Shared>,
    queue: Option<Sender<Command>>,
    done: Mutex<Receiver<()>>,
    writer: Option<JoinHandle<()>>,
}

impl SessionJournal {
    /// Opens (or creates) the journal in `directory` and reads what the previous run left. Fails when it can't be
    /// opened for writing: another Apex window on the same install holds it ([`OpenError::InUse`]), or the folder
    /// isn't writable.
    pub fn open(directory: &Path) -> Result<(Self, ReadResult), OpenError> {
        Self::open_with(directory, JournalOptions::default())
    }

    /// [`open`](Self::open) with explicit options.
    pub fn open_with(directory: &Path, options: JournalOptions) -> Result<(Self, ReadResult), OpenError> {
        fs::create_dir_all(directory).map_err(OpenError::Io)?;
        let path = directory.join(FILE_NAME);
        let mut file = open_file(&path)
            .map_err(|e| if is_sharing_violation(&e) { OpenError::InUse(e) } else { OpenError::Io(e) })?;

        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(OpenError::Io)?;
        let previous = parse(&bytes);
        // A torn tail would sit in front of everything appended from now on; cut it off. Damage further in stays (the
        // reader skips it) until the next rewrite drops it.
        if previous.valid_length < bytes.len() as u64 {
            file.set_len(previous.valid_length).map_err(OpenError::Io)?;
        }
        let length = file.seek(SeekFrom::End(0)).map_err(OpenError::Io)?;

        let shared = Arc::new(Shared::default());
        shared.length.store(length, Ordering::Relaxed);
        let (queue, commands) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        let mut writer = Writer {
            path: path.clone(),
            file: Some(file),
            shared: Arc::clone(&shared),
            pending: Vec::new(),
            deadline: None,
            delay: options.delay,
            dirty: false,
        };
        let handle = thread::Builder::new()
            .name("apex-session-journal".to_owned())
            .spawn(move || {
                writer.run(&commands);
                // Nobody may be waiting any more.
                done_tx.send(()).ok();
            })
            .map_err(OpenError::Io)?;
        let journal = Self {
            directory: directory.to_path_buf(),
            path,
            shared,
            queue: Some(queue),
            done: Mutex::new(done),
            writer: Some(handle),
        };
        Ok((journal, previous))
    }

    /// Reads a journal file without opening it for writing (tests, diagnostics).
    pub fn read(path: &Path) -> io::Result<ReadResult> {
        Ok(parse(&fs::read(path)?))
    }

    /// The journal's folder.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// The journal file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The journal's size after the writes queued so far land (used to decide when to compact).
    pub fn length(&self) -> u64 {
        self.shared.length.load(Ordering::Relaxed)
    }

    /// The first write that failed (disk full, access denied), or `None` while every write has landed.
    pub fn last_error(&self) -> Option<Arc<io::Error>> {
        lock(&self.shared.last_error).clone()
    }

    /// True until a write fails.
    pub fn is_healthy(&self) -> bool {
        self.shared.failures.load(Ordering::Acquire) == 0
    }

    /// Sets what runs, on the writer thread, the first time a write fails. If one already has, it runs now.
    pub fn on_write_failed(&self, hook: impl Fn(&io::Error) + Send + Sync + 'static) {
        let hook: FailureHook = Arc::new(hook);
        *lock(&self.shared.on_failed) = Some(Arc::clone(&hook));
        if let Some(error) = self.last_error() {
            hook(&error);
        }
    }

    /// Queues records to append now. Never blocks. False when the writer is gone.
    pub fn append(&self, entries: Vec<JournalEntry>) -> bool {
        !entries.is_empty() && self.send(Command::Append(entries))
    }

    /// Queues records to append within the journal's delay (250 ms): the writer sets its deadline when the first
    /// record arrives and doesn't move it for later ones, so a long burst of edits still reaches the disk every
    /// quarter second. A newer `set`, `xset` (per GDT, asset and extension) or `tabs` replaces an older one still
    /// waiting, which a replay can't tell apart from writing both. Anything queued with [`append`](Self::append),
    /// [`rewrite`](Self::rewrite) or [`flush`](Self::flush) writes the waiting records first, so the file keeps the
    /// order things happened in. Never blocks.
    pub fn append_deferred(&self, entries: Vec<JournalEntry>) -> bool {
        !entries.is_empty() && self.send(Command::Deferred(entries))
    }

    /// Queues a replacement of the whole journal with `entries` (compaction, discard).
    pub fn rewrite(&self, entries: Vec<JournalEntry>) -> bool {
        self.send(Command::Rewrite(entries))
    }

    /// Rewrites the journal from `build()` when it has grown past 8 MiB. True when it did.
    pub fn compact_if_needed(&self, build: impl FnOnce() -> Vec<JournalEntry>) -> bool {
        self.length() > COMPACT_ABOVE && self.rewrite(build())
    }

    /// Waits until everything queued so far is on disk (flushed through the OS cache). Only for close and crash
    /// handling. False when the writer didn't finish within `timeout` or a write failed.
    pub fn flush(&self, timeout: Duration) -> bool {
        let (done_tx, done_rx) = mpsc::channel();
        if !self.send(Command::Barrier(done_tx)) {
            return false;
        }
        done_rx.recv_timeout(timeout).is_ok() && self.is_healthy()
    }

    /// A clean close: queues the closing `bye` (its absence is how the next launch knows this run crashed), and waits up
    /// to 3 s for everything to reach the disk.
    pub fn close(&self) -> bool {
        self.append(vec![JournalEntry::bye()]);
        self.flush(CLOSE_FLUSH_TIMEOUT)
    }

    /// After a crash: waits up to 2 s for what is queued to reach the disk, without a `bye`.
    pub fn flush_for_crash(&self) -> bool {
        self.flush(CRASH_FLUSH_TIMEOUT)
    }

    fn send(&self, command: Command) -> bool {
        self.queue.as_ref().is_some_and(|q| q.send(command).is_ok())
    }
}

impl Drop for SessionJournal {
    fn drop(&mut self) {
        // Closing the queue lets the writer drain it and stop; a stuck disk doesn't hold the caller for long.
        self.queue = None;
        if lock(&self.done).recv_timeout(DROP_WAIT).is_ok()
            && let Some(handle) = self.writer.take()
        {
            handle.join().ok();
        }
    }
}

/// The writer thread's state.
struct Writer {
    path: PathBuf,
    file: Option<File>,
    shared: Arc<Shared>,
    pending: Vec<JournalEntry>,
    deadline: Option<Instant>,
    delay: Duration,
    dirty: bool,
}

impl Writer {
    fn run(&mut self, commands: &Receiver<Command>) {
        loop {
            let first = match self.deadline {
                None => match commands.recv() {
                    Ok(c) => c,
                    Err(_) => break,
                },
                Some(deadline) => match commands.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(c) => c,
                    Err(RecvTimeoutError::Timeout) => {
                        self.write_pending();
                        self.finish_burst(Vec::new());
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                },
            };
            // A steady stream must not starve the deadline.
            if self.deadline.is_some_and(|d| Instant::now() >= d) {
                self.write_pending();
            }
            // Drain everything queued, then make it durable once: a burst of edits costs one flush.
            let mut barriers = Vec::new();
            self.handle(first, &mut barriers);
            while let Ok(next) = commands.try_recv() {
                self.handle(next, &mut barriers);
            }
            self.finish_burst(barriers);
        }
        self.write_pending();
        self.finish_burst(Vec::new());
    }

    fn handle(&mut self, command: Command, barriers: &mut Vec<Sender<()>>) {
        match command {
            Command::Append(entries) => {
                self.write_pending();
                self.write_entries(&entries);
            }
            Command::Deferred(entries) => {
                for entry in entries {
                    self.defer(entry);
                }
                if self.deadline.is_none() && !self.pending.is_empty() {
                    self.deadline = Some(Instant::now() + self.delay);
                }
            }
            Command::Rewrite(entries) => {
                self.write_pending();
                self.sync();
                if let Err(e) = self.rewrite_now(&entries) {
                    self.fail(e);
                }
            }
            Command::Barrier(done) => {
                self.write_pending();
                barriers.push(done);
            }
        }
    }

    fn defer(&mut self, entry: JournalEntry) {
        let supersedes = |a: &JournalEntry| match entry.op.as_str() {
            OP_SET | OP_XSET => {
                a.op == entry.op && a.gdt == entry.gdt && a.name == entry.name && a.type_ == entry.type_
            }
            OP_TABS => a.op == OP_TABS,
            _ => false,
        };
        match self.pending.iter_mut().find(|a| supersedes(a)) {
            Some(slot) => *slot = entry,
            None => self.pending.push(entry),
        }
    }

    fn write_pending(&mut self) {
        self.deadline = None;
        if self.pending.is_empty() {
            return;
        }
        let entries = std::mem::take(&mut self.pending);
        self.write_entries(&entries);
    }

    fn write_entries(&mut self, entries: &[JournalEntry]) {
        for entry in entries {
            match encode_frame(entry, MAX_RECORD) {
                Ok(frame) => {
                    if let Err(e) = self.write_frame(&frame) {
                        self.fail(e);
                        return;
                    }
                }
                // Only this record is unwritable; the rest still go.
                Err(e) => self.fail(e),
            }
        }
    }

    fn write_frame(&mut self, frame: &[u8]) -> io::Result<()> {
        self.dirty = true;
        self.ensure_open()?.write_all(frame)
    }

    /// The journal file, reopened if a rewrite left it closed.
    fn ensure_open(&mut self) -> io::Result<&mut File> {
        if self.file.is_none() {
            let mut file = open_file(&self.path)?;
            file.seek(SeekFrom::End(0))?;
            self.file = Some(file);
        }
        self.file.as_mut().ok_or_else(|| io::Error::other("the journal is closed"))
    }

    fn sync(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        if let Some(file) = &self.file
            && let Err(e) = file.sync_all()
        {
            self.fail(e);
        }
    }

    fn finish_burst(&mut self, barriers: Vec<Sender<()>>) {
        self.sync();
        if let Some(file) = &self.file
            && let Ok(meta) = file.metadata()
        {
            self.shared.length.store(meta.len(), Ordering::Relaxed);
        }
        for barrier in barriers {
            barrier.send(()).ok();
        }
    }

    fn rewrite_now(&mut self, entries: &[JournalEntry]) -> io::Result<()> {
        let mut tmp_name = self.path.clone().into_os_string();
        tmp_name.push(".tmp");
        let tmp = PathBuf::from(tmp_name);
        let written = Self::write_temp(&tmp, entries);
        if written.is_err() {
            fs::remove_file(&tmp).ok();
            return written;
        }
        // Release our handle, swap the new file in with one rename (atomic on NTFS), reopen for appends. The reopen
        // happens whether or not the rename worked: 0.4.4 left its stream disposed after a failed move, so every
        // later write failed too.
        self.file = None;
        let moved = fs::rename(&tmp, &self.path);
        if moved.is_err() {
            fs::remove_file(&tmp).ok();
        }
        let reopened = self.ensure_open().map(|_| ());
        moved.and(reopened)
    }

    fn write_temp(tmp: &Path, entries: &[JournalEntry]) -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
        let mut file = options.open(tmp)?;
        for entry in entries {
            file.write_all(&encode_frame(entry, MAX_RECORD)?)?;
        }
        file.sync_all()
    }

    fn fail(&self, error: io::Error) {
        if self.shared.failures.fetch_add(1, Ordering::AcqRel) != 0 {
            return;
        }
        let error = Arc::new(error);
        *lock(&self.shared.last_error) = Some(Arc::clone(&error));
        let hook = lock(&self.shared.on_failed).clone();
        if let Some(hook) = hook {
            hook(&error);
        }
    }
}

#[cfg(test)]
pub(super) fn encode_frame_for_tests(entry: &JournalEntry, max_payload: usize) -> io::Result<Vec<u8>> {
    encode_frame(entry, max_payload)
}
