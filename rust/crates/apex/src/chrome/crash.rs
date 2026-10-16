//! Crash handling (AP-BOOT-08..13). A panic is always written to a crash log. One inside [`guarded`] work (a command
//! the UI thread runs) is caught: Apex says so and keeps running. Any other panic on the main thread ends the app
//! with one native message box, since nothing is left to draw one; background work is wrapped by `guard.rs`.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static STARTED: AtomicBool = AtomicBool::new(false);
static REPORTED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// How many [`guarded`] calls this thread is inside.
    static GUARD: Cell<u32> = const { Cell::new(0) };
    /// The log the last panic on this thread wrote, and what it said.
    static LAST: RefCell<(Option<PathBuf>, String)> = const { RefCell::new((None, String::new())) };
}

/// What a caught panic leaves behind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The panic's message.
    pub message: String,
    pub log: Option<PathBuf>,
}

/// The window is up: a failure from here on is "Apex ran into a problem it can't recover from" rather than "couldn't
/// start".
pub fn mark_started() {
    STARTED.store(true, Ordering::SeqCst);
}

/// Installs the panic hook, first thing in `main` (AP-BOOT-08). `dir` is the logs folder.
pub fn install(dir: PathBuf, version: &'static str) {
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        let guarded = GUARD.with(Cell::get) > 0;
        let started = STARTED.load(Ordering::SeqCst);
        let context = match (guarded, started) {
            (true, _) => "command, recovered",
            (false, false) => "startup, fatal",
            (false, true) if name == "main" => "fatal",
            (false, true) => "background, fatal",
        };
        let detail = format!("{info}\n{}", std::backtrace::Backtrace::force_capture());
        let log = ap_files::crash::report(&dir, version, context, &format!("{:?} ({name})", thread.id()), &detail);
        let message = payload_text(info.payload());
        LAST.with(|l| *l.borrow_mut() = (log.clone(), message));
        // Only the main thread's unguarded panic ends the app; it says so once, in the native box.
        if !guarded && name == "main" && !REPORTED.swap(true, Ordering::SeqCst) {
            winx::message_box::show_fatal_error("Apex", &fatal_text(started, log.as_deref(), &dir)).ok();
        }
    }));
}

/// The native box's words: "Apex couldn't start." before the window exists, else the unrecoverable sentence, then
/// the log's path (or the log folder if logging failed).
pub fn fatal_text(started: bool, log: Option<&Path>, dir: &Path) -> String {
    let head = if started {
        "Apex ran into a problem it can't recover from and has to close. Your unsaved changes were kept and come back the next time you open Apex."
    } else {
        "Apex couldn't start."
    };
    let (label, place) = log.map_or(("The log folder is", dir), |l| ("The details are in", l));
    format!("{head}\n\n{label}:\n{}", place.display())
}

/// Runs `work`; a panic inside it is caught (the hook has written the log) and returned instead of ending Apex.
pub fn guarded<R>(work: impl FnOnce() -> R) -> Result<R, Failure> {
    GUARD.with(|g| g.set(g.get() + 1));
    let result = catch_unwind(AssertUnwindSafe(work));
    GUARD.with(|g| g.set(g.get().saturating_sub(1)));
    result.map_err(|payload| {
        let (log, message) = LAST.with(|l| l.borrow().clone());
        Failure { message: if message.is_empty() { payload_text(payload.as_ref()) } else { message }, log }
    })
}

/// The log the last caught failure wrote ("Show log").
pub fn last_log() -> Option<PathBuf> {
    LAST.with(|l| l.borrow().0.clone())
}

/// A panic's message: the text it was raised with.
fn payload_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::panic, reason = "the test raises a panic on purpose")]
    fn ap_boot_09_a_guarded_failure_is_returned_not_fatal() {
        let ok = guarded(|| 2 + 2);
        assert_eq!(ok, Ok(4));
        let failed = guarded(|| -> u32 { std::panic::panic_any("boom") });
        assert_eq!(failed.map_err(|f| f.message), Err("boom".to_owned()));
        // The guard is released: a second one nests from zero.
        assert_eq!(GUARD.with(Cell::get), 0);
    }

    #[test]
    fn ap_boot_08_09_the_native_box_says_what_happened_and_where_the_log_is() {
        let dir = Path::new("C:/logs");
        let log = Path::new("C:/logs/crash-1.log");
        assert_eq!(fatal_text(false, Some(log), dir), "Apex couldn't start.\n\nThe details are in:\nC:/logs/crash-1.log");
        let text = fatal_text(true, None, dir);
        assert!(text.starts_with("Apex ran into a problem it can't recover from and has to close."));
        assert!(text.contains("Your unsaved changes were kept and come back the next time you open Apex."));
        assert!(text.ends_with("The log folder is:\nC:/logs"));
    }
}
