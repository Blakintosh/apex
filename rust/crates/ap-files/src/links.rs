//! Handing `asset://` links to the Apex that is already running (C# `Services/LinkInstance.cs`, AP-BOOT-01..04,
//! AP-LIB-15). Radiant starts a new process for every link it opens; that process sends its links down a named pipe
//! (this user, this Windows session) and exits, so one click doesn't mean one more window. Plain starts of Apex (no
//! link) are unaffected and still open their own window: nothing here makes Apex single-instance, and nothing should
//! until the parity table says so.
//!
//! * [`try_forward`] is the sender: one UTF-8 line per link, CR and LF in a link replaced by spaces.
//! * [`listen`] is the receiver: the first Apex of a user and session owns the pipe `Apex.Links.<user>.<session>`
//!   (guarded by the mutex `Local\<pipe>`); later starts don't listen. It reads at most [`MAX_LINES`] lines of at
//!   most [`MAX_LINE_BYTES`] bytes from a connection, ignores empty lines, and survives a sender that drops mid-message.
//! * [`read_links`] is the line reader itself, over any `BufRead`.
//!
//! Fixed from 0.4.4: its reader took a line of any length (`ReadLineAsync` buffers until the line ends), so one
//! connection could make Apex buffer without limit. A line over [`MAX_LINE_BYTES`] is now dropped without being
//! kept, whatever its length. A link is at most 1024 characters (`ap_model::link`), so nothing real is lost.
//!
//! The pipe is built with `winx::pipes::InboundPipe`, which makes one instance at a time and refuses a name that is
//! taken. While a connection is being read there is therefore no instance waiting, where 0.4.4 kept a second one so
//! "a sender never finds no listener". [`try_forward`] makes up for it by retrying a missing or busy pipe until its
//! connect timeout, which is also how 0.4.4's `Connect(400)` waited for a pipe that wasn't there yet. A pipe with two
//! instances and a current-user-only security descriptor needs `winx` to grow (see the port notes).

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use winx::pipes::{self, InboundPipe};
use winx::single_instance::{self, Instance, InstanceGuard};

/// How long [`try_forward`] waits for a running Apex to be listening.
pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(400);
/// A connection is read for at most this many lines (empty ones count).
pub const MAX_LINES: usize = 64;
/// A line longer than this many bytes is dropped. A link of 1024 characters is at most 3 KiB of UTF-8.
pub const MAX_LINE_BYTES: usize = 4096;

/// `ERROR_PIPE_BUSY`: every instance of the pipe has a client.
const ERROR_PIPE_BUSY: i32 = 231;
/// How long to sleep between tries at a pipe that isn't there yet or is busy.
const RETRY_EVERY: Duration = Duration::from_millis(10);

/// The pipe a running Apex listens on, per user and per Windows session: `Apex.Links.<UserName>.<SessionId>`.
#[must_use]
pub fn pipe_name(user_name: &str, session_id: u32) -> String {
    format!("Apex.Links.{user_name}.{session_id}")
}

/// The mutex that makes the first Apex of a pipe its only listener: `Local\<pipe>`.
#[must_use]
pub fn mutex_name(pipe_name: &str) -> String {
    format!(r"Local\{pipe_name}")
}

fn pipe_path(pipe_name: &str) -> String {
    format!(r"\\.\pipe\{pipe_name}")
}

/// A link as sent: CR and LF replaced by spaces, so it stays one line.
#[must_use]
pub fn sanitize(link: &str) -> String {
    link.replace(['\r', '\n'], " ")
}

/// Sends `links` to a running Apex. True when one took them (this process should then exit); false when none is
/// listening within [`CONNECT_TIMEOUT`], when it can't be reached, or when `links` is empty. `on_connected` runs once
/// the pipe is open and before anything is written: this process got the click, so it is where the running Apex is
/// allowed to come to the front (`AllowSetForegroundWindow(ASFW_ANY)`, AP-BOOT-02).
pub fn try_forward(links: &[String], pipe_name: &str, on_connected: impl FnOnce()) -> bool {
    if links.is_empty() {
        return false;
    }
    let path = pipe_path(pipe_name);
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let mut pipe = loop {
        match OpenOptions::new().write(true).open(&path) {
            Ok(pipe) => break pipe,
            Err(error) => {
                let waiting = error.kind() == ErrorKind::NotFound || error.raw_os_error() == Some(ERROR_PIPE_BUSY);
                if !waiting || Instant::now() >= deadline {
                    return false;
                }
                pause(RETRY_EVERY);
            }
        }
    };
    on_connected();
    let mut message = String::new();
    for link in links {
        message.push_str(&sanitize(link));
        message.push('\n');
    }
    pipe.write_all(message.as_bytes()).and_then(|()| pipe.flush()).is_ok()
}

/// A line reader that never keeps more than [`MAX_LINE_BYTES`] of a line. Lines end at CR, LF or CRLF, as
/// `StreamReader.ReadLine` ends them.
struct Lines<R> {
    reader: R,
    /// The last line ended in CR: a LF right after it is part of that ending.
    skip_lf: bool,
}

/// A line as bytes, and whether it was longer than the cap (then the bytes are not all there).
struct Line {
    bytes: Vec<u8>,
    overlong: bool,
}

impl<R: BufRead> Lines<R> {
    fn next_line(&mut self) -> Option<Line> {
        let mut line = Line { bytes: Vec::new(), overlong: false };
        let mut started = false;
        loop {
            let buf = match self.reader.fill_buf() {
                Ok(buf) => buf,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                // The sender went away mid-message: what came before still counts.
                Err(_) => return started.then_some(line),
            };
            if buf.is_empty() {
                return started.then_some(line);
            }
            if self.skip_lf {
                self.skip_lf = false;
                if buf[0] == b'\n' {
                    self.reader.consume(1);
                    continue;
                }
            }
            let end = buf.iter().position(|&b| b == b'\r' || b == b'\n');
            let part = &buf[..end.unwrap_or(buf.len())];
            if line.overlong || line.bytes.len() + part.len() > MAX_LINE_BYTES {
                line.overlong = true;
                line.bytes = Vec::new();
            } else {
                line.bytes.extend_from_slice(part);
            }
            started = true;
            match end {
                Some(at) => {
                    self.skip_lf = buf[at] == b'\r';
                    self.reader.consume(at + 1);
                    return Some(line);
                }
                None => {
                    let all = buf.len();
                    self.reader.consume(all);
                }
            }
        }
    }
}

/// Reads the links one connection sends: at most [`MAX_LINES`] lines (an empty one counts), each at most
/// [`MAX_LINE_BYTES`] bytes (a longer one is dropped), empty lines ignored, invalid UTF-8 replaced. `on_link` hears
/// each as it is read. A last line with no line ending still counts, as it does for 0.4.4.
pub fn read_links(reader: impl BufRead, mut on_link: impl FnMut(String)) {
    let mut lines = Lines { reader, skip_lf: false };
    for index in 0..MAX_LINES {
        let Some(line) = lines.next_line() else { return };
        if line.overlong {
            continue;
        }
        let text = String::from_utf8_lossy(&line.bytes);
        // `StreamReader` skips a byte order mark at the start of the stream.
        let text = if index == 0 { text.strip_prefix('\u{feff}').unwrap_or(&text) } else { &text };
        if !text.is_empty() {
            on_link(text.to_owned());
        }
    }
}

/// Why [`listen`] didn't start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ListenError {
    /// Another Apex of this user and session owns the pipe. This one doesn't listen (AP-BOOT-03).
    #[error("another Apex is already listening for links")]
    AlreadyListening,
    /// The mutex or the pipe could not be created.
    #[error("couldn't listen for links: {0}")]
    Pipe(String),
}

/// Lets `duration` pass without `thread::sleep`: waits on a channel nobody sends to.
fn pause(duration: Duration) {
    let (_keep_open, nothing) = std::sync::mpsc::channel::<()>();
    let _ = nothing.recv_timeout(duration);
}

/// A running listener. Dropping it stops it.
pub struct LinkListener {
    pipe_name: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// The mutex, held until the listener stops.
    _owner: Option<InstanceGuard>,
}

/// Starts listening on `pipe_name` for links from later starts; `received` runs on the listener's thread with each
/// link. [`ListenError::AlreadyListening`] when another Apex of this user owns the name; the first Apex keeps it for
/// its lifetime (a crashed owner's mutex dies with its process, so its name is free again).
pub fn listen(pipe_name: &str, received: impl Fn(String) + Send + 'static) -> Result<LinkListener, ListenError> {
    let owner = match single_instance::acquire(&mutex_name(pipe_name)) {
        Ok(Instance::First(guard)) => guard,
        Ok(Instance::AlreadyRunning) => return Err(ListenError::AlreadyListening),
        Err(error) => return Err(ListenError::Pipe(error.to_string())),
    };
    let path = pipe_path(pipe_name);
    // The first instance exists before this returns, so a sender started right after never finds no pipe.
    let first = InboundPipe::create(&path).map_err(|e| ListenError::Pipe(e.to_string()))?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread = {
        let stop = Arc::clone(&stop);
        std::thread::Builder::new()
            .name("link-listener".into())
            .spawn(move || serve(&path, first, &stop, &received))
            .map_err(|e| ListenError::Pipe(e.to_string()))?
    };
    Ok(LinkListener { pipe_name: pipe_name.to_owned(), stop, thread: Some(thread), _owner: Some(owner) })
}

/// How many times in a row the next instance may fail to be created before the listener gives up.
const CREATE_ATTEMPTS: u32 = 50;

fn serve(path: &str, first: InboundPipe, stop: &AtomicBool, received: &impl Fn(String)) {
    let mut next = Some(first);
    let mut failures = 0;
    while !stop.load(Ordering::SeqCst) {
        let pipe = match next.take() {
            Some(pipe) => pipe,
            None => match InboundPipe::create(path) {
                Ok(pipe) => {
                    failures = 0;
                    pipe
                }
                Err(_) => {
                    failures += 1;
                    if failures >= CREATE_ATTEMPTS {
                        return;
                    }
                    pause(Duration::from_millis(20));
                    continue;
                }
            },
        };
        // Blocks until a sender connects (or `stop` connects to end the wait).
        let Ok(connection) = pipe.accept() else {
            pause(Duration::from_millis(20));
            continue;
        };
        if stop.load(Ordering::SeqCst) {
            return;
        }
        read_links(BufReader::new(connection), received);
    }
}

impl LinkListener {
    /// The pipe this listens on.
    #[must_use]
    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    /// Stops listening, waits for the listener's thread and lets go of the name, so a later [`listen`] may take it.
    /// A sender that connected and then says nothing keeps the thread until it hangs up; stop gives up waiting after
    /// two seconds and leaves it to end by itself. Idempotent.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.stop_thread();
        self._owner = None;
    }

    fn stop_thread(&mut self) {
        let Some(thread) = self.thread.take() else { return };
        // A connection ends the wait for one. The thread may not be waiting yet (between two instances), so keep
        // connecting until it has gone.
        let path = pipe_path(&self.pipe_name);
        let give_up = Instant::now() + Duration::from_secs(2);
        while !thread.is_finished() && Instant::now() < give_up {
            pipes::release(&path);
            pause(Duration::from_millis(5));
        }
        if thread.is_finished() {
            let _ = thread.join();
        }
    }
}

impl Drop for LinkListener {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests;
