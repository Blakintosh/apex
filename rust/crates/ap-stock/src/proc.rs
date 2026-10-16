//! Starting a child process the way the helper and `gdtdb` need it: piped stdio, no console window, started inside a job
//! object so that "kill the process tree" (C# `Kill(entireProcessTree: true)`) is one call, and a latch that opens when
//! the process is gone so nobody polls.
//!
//! The job leaves its processes running when it is closed (`OnClose::Leave`): a helper that is mid-clone must outlive
//! Apex's window, as it did in 0.4.4.

use std::ffi::OsString;
use std::path::Path;
use std::process::{ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use winx::jobs::{JobObject, OnClose};

use crate::sync::{Latch, lock};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A running child: the means to wait for it and to kill it with everything it started.
#[derive(Clone)]
pub(crate) struct ProcHandle {
    job: Arc<JobObject>,
    exited: Arc<Latch>,
    code: Arc<Mutex<Option<i32>>>,
}

impl ProcHandle {
    pub(crate) fn has_exited(&self) -> bool {
        self.exited.is_open()
    }

    /// Waits for the process to exit; true when it has.
    pub(crate) fn wait_exit(&self, limit: Duration) -> bool {
        self.exited.wait(limit)
    }

    /// The exit code, once the process has exited and Windows gave one.
    pub(crate) fn exit_code(&self) -> Option<i32> {
        *lock(&self.code)
    }

    /// Kills the process and every process it started.
    pub(crate) fn kill_tree(&self) {
        // A job whose processes are already gone has nothing to terminate; that error is not news.
        let _ = self.job.terminate(1);
    }
}

/// A started child with its three pipes.
pub(crate) struct Spawned {
    pub(crate) stdin: ChildStdin,
    pub(crate) stdout: ChildStdout,
    pub(crate) stderr: ChildStderr,
    pub(crate) handle: ProcHandle,
}

/// Starts `exe args` in `cwd` with piped stdio and no window. The error is the reason in words.
pub(crate) fn spawn_piped(exe: &Path, args: &[OsString], cwd: &Path) -> Result<Spawned, String> {
    static PRIVATE: Once = Once::new();
    // The child must get only the pipes made for it, not this process's own (possibly captured) console handles.
    PRIVATE.call_once(winx::processes::keep_std_handles_private);

    let mut command = Command::new(exe);
    command.args(args).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let job = Arc::new(JobObject::new(OnClose::Leave).map_err(|e| e.to_string())?);
    let mut child = job.spawn(&mut command, CREATE_NO_WINDOW).map_err(|e| e.to_string())?;
    let stdin = child.stdin.take().ok_or("the process has no input pipe")?;
    let stdout = child.stdout.take().ok_or("the process has no output pipe")?;
    let stderr = child.stderr.take().ok_or("the process has no error pipe")?;
    let exited = Arc::new(Latch::default());
    let signal = Arc::clone(&exited);
    let code = Arc::new(Mutex::new(None));
    let code_out = Arc::clone(&code);
    std::thread::Builder::new()
        .name("stock child waiter".to_owned())
        .spawn(move || {
            // Holding the child here reaps it; the exit code is kept for the callers that report it.
            if let Ok(status) = child.wait() {
                *lock(&code_out) = status.code();
            }
            signal.open();
        })
        .map_err(|e| e.to_string())?;
    Ok(Spawned { stdin, stdout, stderr, handle: ProcHandle { job, exited, code } })
}
