//! Handing `asset://` links to the Apex that is already running (C# `Services/LinkInstance.cs`, AP-BOOT-01..04,
//! AP-LIB-15). Radiant starts a new process for every link it opens; that process sends its links down a named pipe
//! (this user, this Windows session) and exits, so one click doesn't mean one more window. Plain starts of Apex (no
//! link) are unaffected and still open their own window: nothing here makes Apex single-instance, and nothing should
//! until the parity table says so.
//!
//! * [`try_forward`] is the sender: one UTF-8 line per link, CR and LF in a link replaced by spaces. It uses
//!   `winx::pipes::connect_verified`, which refuses a pipe that another user's (or another session's) process serves,
//!   so a link isn't handed to a squatter on the predictable name.
//! * [`listen`] is the receiver: the first Apex of a user and session owns the pipe `Apex.Links.<user>.<session>`
//!   (guarded by the mutex `Local\<pipe>`); later starts don't listen. It is a `winx::pipes::Server` with
//!   [`INSTANCES`] instances, so while one sender is being read another finds a free instance (0.4.4 kept a second
//!   instance for the same reason), admitting only the current user and cutting off a sender that goes quiet.
//!
//! Fixed from 0.4.4: its reader took a line of any length (`ReadLineAsync` buffers until the line ends), so one
//! connection could make Apex buffer without limit. A line over [`MAX_LINE_BYTES`] is dropped without being kept,
//! and a sender that goes on without a line ending is disconnected. A link is at most 1024 characters
//! (`ap_model::link`), so nothing real is lost. A sender that connects and says nothing is cut off after the server's
//! read deadline (0.4.4 waited on it for ever and served nobody else meanwhile).

use std::io::Write;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use winx::pipes::{self, Server};
use winx::single_instance::{self, Instance, InstanceGuard};

/// How long [`try_forward`] waits for a running Apex to be listening.
pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(400);
/// A line longer than this many bytes is dropped. A link of 1024 characters is at most 3 KiB of UTF-8.
pub const MAX_LINE_BYTES: usize = 4096;
/// Pipe instances the listener keeps, so a sender always finds one free while another is read.
pub const INSTANCES: usize = 2;

/// `HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)`: the pipe isn't there (yet).
const PIPE_NOT_THERE: i32 = 0x8007_0002_u32.cast_signed();
/// How long to sleep between tries at a pipe that isn't there yet.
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
/// listening within [`CONNECT_TIMEOUT`], when the pipe isn't the current user's in this session, or when `links` is
/// empty. `on_connected` runs once the pipe is open and verified and before anything is written: this process got the
/// click, so it is where the running Apex is allowed to come to the front (`AllowSetForegroundWindow(ASFW_ANY)`,
/// AP-BOOT-02).
pub fn try_forward(links: &[String], pipe_name: &str, on_connected: impl FnOnce()) -> bool {
    if links.is_empty() {
        return false;
    }
    let path = pipe_path(pipe_name);
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let mut pipe = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match pipes::connect_verified(&path, left) {
            Ok(pipe) => break pipe,
            // A starting Apex may not have made its pipe yet: that is how 0.4.4's `Connect(400)` waited for it.
            Err(error) if error.code() == PIPE_NOT_THERE && Instant::now() < deadline => pause(RETRY_EVERY),
            Err(_) => return false,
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
    let (_keep_open, nothing) = mpsc::channel::<()>();
    let _ = nothing.recv_timeout(duration);
}

/// A running listener. Dropping it stops it.
pub struct LinkListener {
    pipe_name: String,
    server: Option<Server>,
    /// The mutex, held until the listener stops.
    _owner: Option<InstanceGuard>,
}

/// Starts listening on `pipe_name` for links from later starts; `received` runs on the server's threads with each
/// link (possibly two at once). [`ListenError::AlreadyListening`] when another Apex of this user owns the name; the
/// first Apex keeps it for its lifetime (a crashed owner's mutex dies with its process, so its name is free again).
pub fn listen(pipe_name: &str, received: impl Fn(String) + Send + Sync + 'static) -> Result<LinkListener, ListenError> {
    let owner = match single_instance::acquire(&mutex_name(pipe_name)) {
        Ok(Instance::First(guard)) => guard,
        Ok(Instance::AlreadyRunning) => return Err(ListenError::AlreadyListening),
        Err(error) => return Err(ListenError::Pipe(error.to_string())),
    };
    // Every instance exists before this returns, so a sender started right after never finds no pipe.
    let server = Server::new(&pipe_path(pipe_name), INSTANCES, MAX_LINE_BYTES, received)
        .map_err(|e| ListenError::Pipe(e.to_string()))?;
    Ok(LinkListener { pipe_name: pipe_name.to_owned(), server: Some(server), _owner: Some(owner) })
}

impl LinkListener {
    /// The pipe this listens on.
    #[must_use]
    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    /// Stops listening, waits for the server's threads and lets go of the name, so a later [`listen`] may take it.
    /// Idempotent.
    pub fn stop(&mut self) {
        self.server = None;
        self._owner = None;
    }
}

#[cfg(test)]
mod tests;
