//! `stocklib serve` as a child process: JSON lines over stdio (docs/protocol.md of the helper). Apex never links the
//! helper's code; everything that needs the game's fastfiles goes through here. Requests run in the order the helper
//! takes them (an `index` answers later, in the background); progress events come back on the thread that reads the
//! pipe.
//!
//! Threads, not tasks: each call blocks its caller until the answer arrives, so the caller runs it where blocking is
//! fine (a background executor), and any number can wait on one helper at once.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{BufReader, Write};
use std::path::Path;
use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::error::StockError;
use crate::lines::{Line, read_line, sniff_id};
use crate::proc::{ProcHandle, spawn_piped};
use crate::sync::{CancelToken, Latch, lock};

/// How much of the helper's error output is kept, for a message when it fails.
pub const STDERR_KEEP: usize = 8192;

/// Methods that write into the install: the helper must be allowed to finish them.
pub const WRITING_METHODS: [&str; 3] = ["extract", "undo", "sound_export"];

/// Progress events of one request: called with each event object, on the thread that reads the helper's pipe.
pub type EventHandler = Arc<dyn Fn(&Value) + Send + Sync>;

/// The limits a helper runs under; the defaults are the 0.4.4 ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelperSettings {
    /// How long the helper has to say it is ready.
    pub ready_timeout: Duration,
    /// How long an idle helper gets to exit after it is closed (its shutdown takes about 2.5 s), before it is killed.
    pub shutdown_grace: Duration,
    /// The longest line of its output Apex will read (0.4.4 had none).
    pub max_line: usize,
}

impl Default for HelperSettings {
    fn default() -> Self {
        Self { ready_timeout: Duration::from_secs(20), shutdown_grace: Duration::from_secs(10), max_line: 64 * 1024 * 1024 }
    }
}

struct Pending {
    reply: Sender<Result<Value, StockError>>,
    method: String,
    on_event: Option<EventHandler>,
    /// Set by whoever answers first: the dispatcher, or the cancel hook.
    done: Arc<AtomicBool>,
}

#[derive(Default)]
struct Ready {
    state: Mutex<Option<Result<String, StockError>>>,
    changed: Condvar,
}

impl Ready {
    fn set(&self, value: Result<String, StockError>) {
        let mut state = lock(&self.state);
        if state.is_none() {
            *state = Some(value);
        }
        self.changed.notify_all();
    }

    fn wake(&self) {
        let _held = lock(&self.state);
        self.changed.notify_all();
    }
}

struct Shared {
    pending: Mutex<HashMap<u64, Pending>>,
    ready: Ready,
    stderr: Mutex<String>,
    stderr_done: Latch,
    next_id: AtomicU64,
    disposed: AtomicBool,
    /// The helper's output ended: whatever the process is doing, nothing more will be answered.
    output_ended: AtomicBool,
    stdin: Mutex<Option<ChildStdin>>,
}

impl Shared {
    fn write_line(&self, text: &str) -> bool {
        let mut stdin = lock(&self.stdin);
        let Some(pipe) = stdin.as_mut() else {
            return false;
        };
        pipe.write_all(text.as_bytes()).and_then(|()| pipe.write_all(b"
")).and_then(|()| pipe.flush()).is_ok()
    }

    /// Tells the helper to drop request `id` (protocol.md "cancel"). A helper without `cancel` answers "unknown
    /// method" to an id nobody waits for.
    fn send_cancel(&self, id: u64) {
        if self.disposed.load(Ordering::Acquire) {
            return;
        }
        lock(&self.pending).remove(&id);
        let request = json!({ "id": self.next_id.fetch_add(1, Ordering::AcqRel) + 1, "method": "cancel", "params": { "id": id } });
        let _ = self.write_line(&request.to_string());
    }

    fn fail_all(&self, error: &StockError) {
        let all: Vec<Pending> = lock(&self.pending).drain().map(|(_, p)| p).collect();
        for pending in all {
            if !pending.done.swap(true, Ordering::AcqRel) {
                let _ = pending.reply.send(Err(error.clone()));
            }
        }
    }

    fn diagnostics(&self) -> String {
        lock(&self.stderr).clone()
    }

    fn gone(&self) -> StockError {
        let tail = self.diagnostics();
        let tail = tail.trim();
        StockError::helper(if tail.is_empty() { "The stock helper stopped.".to_owned() } else { format!("The stock helper stopped: {tail}") })
    }
}

/// A running `stocklib serve`.
pub struct StockHelper {
    shared: Arc<Shared>,
    proc: ProcHandle,
    settings: HelperSettings,
}

impl std::fmt::Debug for StockHelper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StockHelper").field("running", &self.is_running()).finish_non_exhaustive()
    }
}

impl StockHelper {
    /// Starts `exe serve [--install X] [--db Y]` in the exe's folder. The error is the reason the process can't start.
    pub fn start(exe: &Path, install: Option<&str>, db: Option<&Path>, settings: HelperSettings) -> Result<Self, String> {
        let mut args: Vec<OsString> = vec!["serve".into()];
        if let Some(install) = install.filter(|i| !i.is_empty()) {
            args.push("--install".into());
            args.push(install.into());
        }
        if let Some(db) = db.filter(|d| !d.as_os_str().is_empty()) {
            args.push("--db".into());
            args.push(db.as_os_str().to_owned());
        }
        let cwd = exe.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        let spawned = spawn_piped(exe, &args, cwd)?;
        let shared = Arc::new(Shared {
            pending: Mutex::default(),
            ready: Ready::default(),
            stderr: Mutex::default(),
            stderr_done: Latch::default(),
            next_id: AtomicU64::new(0),
            disposed: AtomicBool::new(false),
            output_ended: AtomicBool::new(false),
            stdin: Mutex::new(Some(spawned.stdin)),
        });
        let errors = Arc::clone(&shared);
        let stderr = spawned.stderr;
        spawn_named("stocklib stderr", move || read_stderr(&errors, stderr))?;
        let reader = Arc::clone(&shared);
        let stdout = spawned.stdout;
        spawn_named("stocklib reader", move || read_stdout(&reader, stdout, settings.max_line))?;
        Ok(Self { shared, proc: spawned.handle, settings })
    }

    /// The process is alive, its output open, and the helper not closed.
    pub fn is_running(&self) -> bool {
        !self.shared.disposed.load(Ordering::Acquire) && !self.shared.output_ended.load(Ordering::Acquire) && !self.proc.has_exited()
    }

    /// Waits for the process to be gone; true when it is. (After [`StockHelper::close`], for tests and shutdown.)
    pub fn wait_exit(&self, limit: Duration) -> bool {
        self.proc.wait_exit(limit)
    }

    /// The tail of what the helper wrote to its error pipe (for a message when it fails).
    pub fn diagnostics(&self) -> String {
        self.shared.diagnostics()
    }

    /// A request that writes files (a clone, its undo, a sound export) is waiting for its answer.
    pub fn is_writing(&self) -> bool {
        !self.shared.disposed.load(Ordering::Acquire)
            && lock(&self.shared.pending).values().any(|p| WRITING_METHODS.contains(&p.method.as_str()))
    }

    /// Waits for the helper's ready event; its version. Fails if the helper stops first, after `limit`, or when
    /// `cancel` fires.
    pub fn wait_ready(&self, limit: Duration, cancel: &CancelToken) -> Result<String, StockError> {
        let ready = &self.shared.ready;
        let shared = Arc::clone(&self.shared);
        let _registration = cancel.on_cancel(move || shared.ready.wake());
        let deadline = Instant::now() + limit;
        let mut state = lock(&ready.state);
        loop {
            if let Some(result) = state.clone() {
                return result;
            }
            if cancel.is_cancelled() {
                return Err(StockError::Cancelled);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(StockError::Timeout);
            }
            state = ready.changed.wait_timeout(state, deadline - now).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Sends a request and waits for its answer. `on_event` gets the progress events the helper sends with the
    /// request's id, on the thread that reads the pipe. Cancelling stops the wait and tells the helper (protocol.md
    /// "cancel"): a queued request is dropped, a running reader's answer is replaced. Writes (extract, undo,
    /// sound_export) are left alone: they answer with what they wrote, and the helper still counts as writing until
    /// they do.
    pub fn call(
        &self,
        method: &str,
        params: Option<Map<String, Value>>,
        on_event: Option<EventHandler>,
        cancel: &CancelToken,
    ) -> Result<Value, StockError> {
        if self.shared.disposed.load(Ordering::Acquire) {
            return Err(StockError::helper("The stock helper is closed."));
        }
        let id = self.shared.next_id.fetch_add(1, Ordering::AcqRel) + 1;
        let (reply, answer) = channel();
        let done = Arc::new(AtomicBool::new(false));
        lock(&self.shared.pending)
            .insert(id, Pending { reply: reply.clone(), method: method.to_owned(), on_event, done: Arc::clone(&done) });
        let mut request = Map::new();
        request.insert("id".to_owned(), json!(id));
        request.insert("method".to_owned(), json!(method));
        if let Some(params) = params.filter(|p| !p.is_empty()) {
            request.insert("params".to_owned(), Value::Object(params));
        }
        if !self.shared.write_line(&Value::Object(request).to_string()) {
            lock(&self.shared.pending).remove(&id);
            return Err(StockError::helper("The stock helper is not answering."));
        }
        let writes = WRITING_METHODS.contains(&method);
        let shared = Arc::clone(&self.shared);
        let hook_done = Arc::clone(&done);
        let _registration = cancel.on_cancel(move || {
            if hook_done.swap(true, Ordering::AcqRel) {
                return;
            }
            let _ = reply.send(Err(StockError::Cancelled));
            if !writes {
                shared.send_cancel(id);
            }
        });
        answer.recv().unwrap_or_else(|_| Err(self.shared.gone()))
    }

    /// Asks the helper to shut down and closes its input, without waiting. A helper with no writes in flight gets a
    /// grace period off-thread, then is killed with everything it started; one that is writing is never killed, so a
    /// clone or undo isn't cut off part way: it finishes, sees its input closed and exits.
    pub fn close(&self) {
        if self.shared.disposed.swap(true, Ordering::AcqRel) {
            return;
        }
        let writing = lock(&self.shared.pending).values().any(|p| WRITING_METHODS.contains(&p.method.as_str()));
        {
            let mut stdin = lock(&self.shared.stdin);
            if let Some(mut pipe) = stdin.take() {
                let _ = pipe.write_all(b"{\"id\":0,\"method\":\"shutdown\"}\n");
                let _ = pipe.flush();
            }
        }
        if writing || self.proc.has_exited() {
            return;
        }
        let proc = self.proc.clone();
        let grace = self.settings.shutdown_grace;
        let _ = spawn_named("stocklib shutdown", move || {
            if !proc.wait_exit(grace) {
                proc.kill_tree();
            }
        });
    }
}

impl Drop for StockHelper {
    fn drop(&mut self) {
        self.close();
    }
}

fn spawn_named(name: &str, body: impl FnOnce() + Send + 'static) -> Result<(), String> {
    std::thread::Builder::new().name(name.to_owned()).spawn(body).map(|_| ()).map_err(|e| e.to_string())
}

fn read_stderr(shared: &Shared, stderr: std::process::ChildStderr) {
    let mut reader = BufReader::new(stderr);
    while let Ok(line) = read_line(&mut reader, 64 * 1024) {
        let text = match line {
            Line::End => break,
            Line::Text(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Line::TooLong { head, .. } => String::from_utf8_lossy(&head).into_owned(),
        };
        let mut kept = lock(&shared.stderr);
        kept.push_str(&text);
        kept.push('\n');
        let count = kept.chars().count();
        if count > STDERR_KEEP {
            let cut = kept.char_indices().nth(count - STDERR_KEEP).map_or(0, |(i, _)| i);
            kept.drain(..cut);
        }
    }
    shared.stderr_done.open();
}

fn read_stdout(shared: &Shared, stdout: std::process::ChildStdout, max_line: usize) {
    let mut reader = BufReader::new(stdout);
    while let Ok(line) = read_line(&mut reader, max_line) {
        match line {
            Line::End => break,
            Line::Text(bytes) if bytes.is_empty() => {}
            // A line that is not protocol (the helper keeps stdout for protocol only; this is a stray).
            Line::Text(bytes) => {
                if let Ok(message) = serde_json::from_slice::<Value>(&bytes) {
                    dispatch(shared, &message);
                }
            }
            Line::TooLong { head, tail, len } => oversize(shared, sniff_id(&head, &tail), len),
        }
    }
    shared.output_ended.store(true, Ordering::Release);
    // The process is going or gone; its last words are on the error pipe, which may take a moment to drain.
    shared.stderr_done.wait(Duration::from_secs(1));
    let gone = shared.gone();
    shared.ready.set(Err(gone.clone()));
    shared.fail_all(&gone);
}

/// An answer too long to read. Its request fails with that said; when its id can't be found nothing can be matched,
/// so every request waiting fails rather than hang.
fn oversize(shared: &Shared, id: Option<u64>, len: usize) {
    let error = StockError::helper(format!("The stock helper sent an answer of {}, more than Apex reads.", size_text(len)));
    let pending = id.and_then(|id| lock(&shared.pending).remove(&id));
    match (id, pending) {
        (Some(_), Some(p)) => {
            if !p.done.swap(true, Ordering::AcqRel) {
                let _ = p.reply.send(Err(error));
            }
        }
        (Some(_), None) => {}
        (None, _) => shared.fail_all(&error),
    }
}

/// "800 KiB", "12.5 MiB".
fn size_text(bytes: usize) -> String {
    const MIB: usize = 1024 * 1024;
    if bytes >= MIB {
        #[allow(clippy::cast_precision_loss)]
        let mib = bytes as f64 / MIB as f64;
        format!("{mib:.1} MiB")
    } else {
        format!("{} KiB", bytes.div_ceil(1024))
    }
}

fn dispatch(shared: &Shared, message: &Value) {
    let Some(object) = message.as_object() else {
        return;
    };
    let Some(id_value) = object.get("id") else {
        if object.get("event").and_then(Value::as_str) == Some("ready") {
            let version = object.get("version").and_then(Value::as_str).unwrap_or("").to_owned();
            shared.ready.set(Ok(version));
        }
        return;
    };
    let Some(id) = id_value.as_i64().and_then(|n| u64::try_from(n).ok()) else {
        return;
    };
    if object.contains_key("event") {
        let handler = lock(&shared.pending).get(&id).and_then(|p| p.on_event.clone());
        if let Some(handler) = handler {
            handler(message);
        }
        return;
    }
    let Some(pending) = lock(&shared.pending).remove(&id) else {
        return;
    };
    let outcome = match object.get("error") {
        Some(error) => Err(error_of(error)),
        None => Ok(object.get("result").cloned().unwrap_or(Value::Null)),
    };
    if !pending.done.swap(true, Ordering::AcqRel) {
        let _ = pending.reply.send(outcome);
    }
}

/// The helper's `error`: an object's `message` (and `data.manifest` of a failed extract), or the value's own text.
fn error_of(error: &Value) -> StockError {
    let Some(object) = error.as_object() else {
        return StockError::helper(error.as_str().map_or_else(|| error.to_string(), str::to_owned));
    };
    let message = object.get("message").map(|m| m.as_str().unwrap_or("error").to_owned());
    let manifest = object
        .get("data")
        .and_then(|d| d.get("manifest"))
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
        .map(str::to_owned);
    StockError::Helper { message: message.unwrap_or_else(|| error.to_string()), manifest }
}
