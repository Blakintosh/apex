//! `gdtdb /update`: the mod tools' GDT database (what the linker reads) learns of the GDT entries a clone wrote or an
//! undo took away. Apex's own index follows the files on its own (the GDT watcher); the linker does not.

use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use crate::proc::spawn_piped;

/// How long the update gets before it is stopped.
pub const UPDATE_TIMEOUT: Duration = Duration::from_secs(240);

/// How an update went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GdtDbUpdate {
    pub ok: bool,
    /// Words for the user; empty when it went well.
    pub message: String,
}

impl GdtDbUpdate {
    fn failed(message: impl Into<String>) -> Self {
        Self { ok: false, message: message.into() }
    }
}

/// Runs `<bo3>\gdtdb\gdtdb.exe /update`, killing it and its children after `timeout` ([`UPDATE_TIMEOUT`] in the app).
/// Blocks until it ends; call it off the UI thread.
pub fn run(bo3_root: Option<&Path>, timeout: Duration) -> GdtDbUpdate {
    let exe = bo3_root.map(|root| root.join("gdtdb").join("gdtdb.exe"));
    let Some(exe) = exe.filter(|e| e.is_file()) else {
        return GdtDbUpdate::failed("gdtdb.exe isn't in the install, so run its update before linking.");
    };
    let cwd = exe.parent().unwrap_or_else(|| Path::new("."));
    let args: [OsString; 1] = ["/update".into()];
    let spawned = match spawn_piped(&exe, &args, cwd) {
        Ok(spawned) => spawned,
        Err(reason) => return GdtDbUpdate::failed(reason),
    };
    // Its input is not used; closing it means a prompt can't wait on it.
    drop(spawned.stdin);
    // Both pipes are drained so a chatty update can't fill one and stall.
    drain(spawned.stdout);
    drain(spawned.stderr);
    if !spawned.handle.wait_exit(timeout) {
        spawned.handle.kill_tree();
        return GdtDbUpdate::failed("gdtdb took too long. Run its update before linking.");
    }
    // The waiter sets the code just before it opens the latch the wait above watched, so it is there now.
    match spawned.handle.exit_code() {
        Some(0) => GdtDbUpdate { ok: true, message: String::new() },
        Some(code) => GdtDbUpdate::failed(format!("gdtdb stopped with code {code}.")),
        None => GdtDbUpdate::failed("gdtdb stopped with code -1."),
    }
}

fn drain(mut pipe: impl Read + Send + 'static) {
    let _ = std::thread::Builder::new().name("gdtdb output".to_owned()).spawn(move || {
        let _ = std::io::copy(&mut pipe, &mut std::io::sink());
    });
}
