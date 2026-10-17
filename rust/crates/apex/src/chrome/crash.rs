//! Crash handling (AP-BOOT-08..13). A panic is always written to a crash log. One inside [`guarded`] work (a command,
//! a frame, a handler or a deferred callback the UI thread runs) is caught when Apex can recover from it: Apex says so
//! in a banner and keeps running. One it can't recover from, and any other panic on the main thread, ends the app with
//! one native message box, since nothing is left to draw one, after the session journal is flushed (the hook
//! `persist/session.rs` chains). Background work is wrapped by `guard.rs` and logged as an unobserved task.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

static STARTED: AtomicBool = AtomicBool::new(false);
static REPORTED: AtomicBool = AtomicBool::new(false);
/// Logs written this run: past [`MAX_LOGS_PER_RUN`] a failure is still handled but writes nothing (a render that
/// fails every frame must not fill the disk).
static LOGGED: AtomicUsize = AtomicUsize::new(0);
const MAX_LOGS_PER_RUN: usize = 50;

/// How long after a command ran a failure is blamed on it (AP-BOOT-13).
const RECENT_COMMAND_MS: u64 = 2000;

thread_local! {
    /// The command run last and when (the app clock's milliseconds): commands and the failures they cause are the UI
    /// thread's.
    static LAST_COMMAND: RefCell<Option<(String, u64)>> = const { RefCell::new(None) };
    /// How many [`guarded`] calls this thread is inside.
    static GUARD: Cell<u32> = const { Cell::new(0) };
    /// How many pieces of background work (`guard.rs`) this thread is inside.
    static BACKGROUND: Cell<u32> = const { Cell::new(0) };
    /// What the work this thread is running is for ("preview of x (xmodel)"): the crash log's context names it.
    static LABEL: RefCell<Option<String>> = const { RefCell::new(None) };
    /// What the last panic on this thread left behind.
    static LAST: RefCell<Last> = const { RefCell::new(Last { log: None, message: String::new(), area: None, recoverable: true }) };
}

struct Last {
    log: Option<PathBuf>,
    message: String,
    area: Option<&'static str>,
    recoverable: bool,
}

/// What a caught panic leaves behind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The panic's message.
    pub message: String,
    pub log: Option<PathBuf>,
    /// The part of the window the stack came from ("The preview"), when it names one (AP-BOOT-13).
    pub area: Option<&'static str>,
}

/// The window is up: a failure from here on is "Apex ran into a problem it can't recover from" rather than "couldn't
/// start".
pub fn mark_started() {
    STARTED.store(true, Ordering::SeqCst);
}

/// Whether Apex can carry on after a panic that said `message` (AP-BOOT-09). An allocation that failed or a blown
/// stack is the runtime's own fault (C# `OutOfMemoryException`, `InsufficientExecutionStackException`...): it ends the
/// app after the journal is flushed. An ordinary bug in a handler loses that handler's work and the app goes on.
pub fn is_recoverable(message: &str) -> bool {
    const FATAL: [&str; 6] =
        ["out of memory", "memory allocation of", "stack overflow", "access violation", "invalid program", "bad image format"];
    let lower = message.to_ascii_lowercase();
    !FATAL.iter().any(|f| lower.contains(f))
}

/// The part of the window a panic's backtrace came from, by the first frame in one of the app's areas
/// (C# `FailedAction`): the preview, the notetracks, the table, Compare, the Explorer, the Inspector, saving, the
/// editor.
pub fn area_of_stack(backtrace: &str) -> Option<&'static str> {
    for line in backtrace.lines() {
        let mut from = 0;
        while let Some(at) = line[from..].find("apex::") {
            let start = from + at;
            from = start + "apex::".len();
            if line[..start].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            if let Some(area) = area_of_path(&line[from..]) {
                return Some(area);
            }
        }
    }
    None
}

fn area_of_path(path: &str) -> Option<&'static str> {
    let starts = |p: &str| path.starts_with(p);
    Some(if starts("preview::") {
        "The preview"
    } else if starts("notetracks::") {
        "The notetracks"
    } else if starts("table::") {
        "The table"
    } else if starts("compare::") {
        "Compare"
    } else if starts("explorer::") {
        "The Explorer"
    } else if starts("editor::inspector") {
        "The Inspector"
    } else if starts("persist::save") {
        "Saving"
    } else if starts("editor::") || starts("cells::") {
        "The editor"
    } else {
        return None;
    })
}

/// Remembers the command that is about to run: a failure in the next two seconds is reported by its name.
pub fn note_command(name: &str) {
    let at = crate::clock::now().0;
    LAST_COMMAND.with(|last| *last.borrow_mut() = Some((name.to_owned(), at)));
}

fn recent_command(last: Option<&(String, u64)>, now: u64) -> Option<String> {
    last.filter(|(_, at)| now.saturating_sub(*at) < RECENT_COMMAND_MS).map(|(name, _)| name.trim_end_matches('…').to_owned())
}

/// The command run in the last two seconds, if any.
pub fn recent_command_name() -> Option<String> {
    let now = crate::clock::now().0;
    LAST_COMMAND.with(|last| recent_command(last.borrow().as_ref(), now))
}

/// The banner for a recovered failure (AP-BOOT-13): its text, then the tooltip (`<Type>: <message>`, then the log's
/// path). `command` is the one run in the last two seconds; without it the area the stack came from; without that
/// the generic line.
pub fn recovered_banner(failure: &Failure, command: Option<&str>, session_kept: bool) -> (String, String) {
    let kept = if session_kept { " Your changes are kept." } else { "" };
    let text = match command.map(|c| format!("“{c}”")).or_else(|| failure.area.map(str::to_owned)) {
        Some(what) => format!("{what} stopped: something went wrong inside Apex.{kept}"),
        None => format!("Something went wrong and Apex stopped that action.{kept}"),
    };
    let mut detail = format!("Panic: {}", failure.message);
    if let Some(log) = &failure.log {
        detail.push('\n');
        detail.push_str(&log.display().to_string());
    }
    (text, detail)
}

/// Runs `work` as background work: a panic in it that something catches (`guard.rs`) is logged as an unobserved task
/// and nothing else is shown (AP-BOOT-11).
pub fn background<R>(work: impl FnOnce() -> R) -> R {
    BACKGROUND.with(|b| b.set(b.get() + 1));
    let result = catch_unwind(AssertUnwindSafe(work));
    BACKGROUND.with(|b| b.set(b.get().saturating_sub(1)));
    result.unwrap_or_else(|payload| resume_unwind(payload))
}

/// Runs `work` under `label`: a panic in it is written to the crash log as `<context>: <label>` (AP-PREV-08, C#
/// `CrashGuard.WriteLog(ex, "preview of {name} ({type})")`).
pub fn labelled<R>(label: String, work: impl FnOnce() -> R) -> R {
    let before = LABEL.with(|l| l.replace(Some(label)));
    let result = catch_unwind(AssertUnwindSafe(work));
    LABEL.with(|l| *l.borrow_mut() = before);
    result.unwrap_or_else(|payload| resume_unwind(payload))
}

/// The context a crash log's header carries: what kind of failure, then what the work was for.
pub fn context_text(kind: &str, label: Option<&str>) -> String {
    match label {
        Some(l) => format!("{kind}: {l}"),
        None => kind.to_owned(),
    }
}

/// Installs the panic hook, first thing in `main` (AP-BOOT-08). `dir` is the logs folder.
pub fn install(dir: PathBuf, version: &'static str) {
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        let message = payload_text(info.payload());
        let recoverable = is_recoverable(&message);
        let guarded = GUARD.with(Cell::get) > 0;
        let background = BACKGROUND.with(Cell::get) > 0;
        let started = STARTED.load(Ordering::SeqCst);
        let main = name == "main";
        let context = match (background, guarded, started) {
            (true, _, _) => "unobserved task",
            (_, true, _) if recoverable => "ui handler, recovered",
            (_, true, _) => "ui handler, fatal",
            (_, false, false) => "startup, fatal",
            (_, false, true) if main => "fatal",
            (_, false, true) => "background, fatal",
        };
        let label = LABEL.with(|l| l.borrow().clone());
        let context = context_text(context, label.as_deref());
        let context = context.as_str();
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let detail = format!("{info}\n{backtrace}");
        let log = (LOGGED.fetch_add(1, Ordering::SeqCst) < MAX_LOGS_PER_RUN)
            .then(|| ap_files::crash::report(&dir, version, context, &format!("{:?} ({name})", thread.id()), &detail))
            .flatten();
        let area = area_of_stack(&backtrace);
        LAST.with(|l| *l.borrow_mut() = Last { log: log.clone(), message, area, recoverable });
        // Only the main thread's panic that nothing recovers ends the app; it says so once, in the native box.
        let ends_the_app = main && !background && !(guarded && recoverable);
        if ends_the_app && !REPORTED.swap(true, Ordering::SeqCst) {
            show_box(&fatal_text(started, log.as_deref(), &dir));
        }
    }));
}

/// A test run sets this to a file: the box's text goes there instead of onto the screen (AP-BOOT-08, AP-BOOT-10).
const BOX_FILE_VARIABLE: &str = "APEX_FATAL_BOX_FILE";

/// The one native task-modal error box. With [`BOX_FILE_VARIABLE`] set the text is written to that file instead, so a
/// test can run a fatal panic in a subprocess without a message box.
#[allow(clippy::disallowed_methods, reason = "a test switch writes the text to a file")]
fn show_box(text: &str) {
    if let Some(file) = std::env::var_os(BOX_FILE_VARIABLE).filter(|f| !f.is_empty()) {
        std::fs::write(file, text).ok();
        return;
    }
    winx::message_box::show_fatal_error("Apex", text).ok();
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

/// Runs `work` (a command, a frame, a handler); a panic inside it that Apex can recover from is caught (the hook has
/// written the log) and returned instead of ending Apex (AP-BOOT-09). One that can't goes on up: the hook has already
/// shown the box, and the journal was flushed.
pub fn guarded<R>(work: impl FnOnce() -> R) -> Result<R, Failure> {
    GUARD.with(|g| g.set(g.get() + 1));
    let result = catch_unwind(AssertUnwindSafe(work));
    GUARD.with(|g| g.set(g.get().saturating_sub(1)));
    result.map_err(|payload| {
        let (log, message, area, recoverable) = LAST.with(|l| {
            let l = l.borrow();
            (l.log.clone(), l.message.clone(), l.area, l.recoverable)
        });
        if !recoverable {
            resume_unwind(payload);
        }
        let message = if message.is_empty() { payload_text(payload.as_ref()) } else { message };
        Failure { message, log, area }
    })
}

/// The log the last caught failure wrote ("Show log").
pub fn last_log() -> Option<PathBuf> {
    LAST.with(|l| l.borrow().log.clone())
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
    #![allow(clippy::disallowed_methods, reason = "the tests run a subprocess in a scratch folder and read what it left")]
    use super::*;

    #[test]
    fn ap_prev_08_a_preview_failure_is_logged_with_the_asset_and_its_type() {
        assert_eq!(context_text("unobserved task", Some("preview of vm_x (xanim)")), "unobserved task: preview of vm_x (xanim)");
        assert_eq!(context_text("fatal", None), "fatal");
        let seen = labelled("preview of a (xmodel)".into(), || LABEL.with(|l| l.borrow().clone()));
        assert_eq!(seen.as_deref(), Some("preview of a (xmodel)"));
        assert_eq!(LABEL.with(|l| l.borrow().clone()), None, "the label ends with the work");
    }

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
    fn ap_boot_09_only_runtime_faults_are_unrecoverable() {
        assert!(is_recoverable("index out of bounds: the len is 3 but the index is 7"));
        assert!(is_recoverable("called `Option::unwrap()` on a `None` value"));
        assert!(!is_recoverable("memory allocation of 4294967296 bytes failed"));
        assert!(!is_recoverable("Out of memory"));
        assert!(!is_recoverable("thread 'main' has overflowed its stack: stack overflow"));
    }

    #[test]
    fn ap_boot_13_the_area_is_named_from_the_first_frame_in_one() {
        let trace = "   0: std::panicking::begin_panic\n   1: apex::chrome::crash::guarded\n   2: apex::editor::inspector::used_by\n   3: apex::editor::form::row\n   4: apex::workbench::render";
        assert_eq!(area_of_stack(trace), Some("The Inspector"));
        assert_eq!(area_of_stack("   1: apex::preview::pane::Pane::paint::{{closure}}"), Some("The preview"));
        assert_eq!(area_of_stack("   1: apex::persist::save::Persist::apply_result"), Some("Saving"));
        assert_eq!(area_of_stack("   1: apex::editor::Editor::history"), Some("The editor"));
        assert_eq!(area_of_stack("   1: apex::explorer::Explorer::rebuild"), Some("The Explorer"));
        assert_eq!(area_of_stack("   1: apex::table::Table::new\n  2: apex::compare::x"), Some("The table"));
        assert_eq!(area_of_stack("   1: apex::notetracks::strip::paint"), Some("The notetracks"));
        assert_eq!(area_of_stack("   1: apex::compare::x"), Some("Compare"));
        // Frames outside the app's areas, and crates whose names merely end in "apex", name nothing.
        assert_eq!(area_of_stack("   1: apex::workbench::render\n   2: not_apex::preview::x"), None);
        assert_eq!(area_of_stack(""), None);
    }

    #[test]
    fn ap_boot_13_the_banner_names_the_command_then_the_area_then_nothing() {
        let failure = Failure { message: "boom".into(), log: Some(PathBuf::from("C:/logs/crash-1.log")), area: Some("The preview") };
        let (text, detail) = recovered_banner(&failure, Some("Rename"), true);
        assert_eq!(text, "“Rename” stopped: something went wrong inside Apex. Your changes are kept.");
        assert_eq!(detail, "Panic: boom\nC:/logs/crash-1.log");
        let (text, _) = recovered_banner(&failure, None, false);
        assert_eq!(text, "The preview stopped: something went wrong inside Apex.");
        let bare = Failure { area: None, log: None, ..failure };
        let (text, detail) = recovered_banner(&bare, None, true);
        assert_eq!(text, "Something went wrong and Apex stopped that action. Your changes are kept.");
        assert_eq!(detail, "Panic: boom");
    }

    #[test]
    fn ap_boot_13_a_command_counts_for_two_seconds() {
        let last = Some(("Rename…".to_owned(), 10_000));
        assert_eq!(recent_command(last.as_ref(), 11_999).as_deref(), Some("Rename"));
        assert_eq!(recent_command(last.as_ref(), 12_000), None);
        assert_eq!(recent_command(None, 0), None);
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

    /// The child half of [`ap_boot_10_a_fatal_panic_logs_flushes_the_journal_and_shows_the_box`]: does nothing unless
    /// the parent set `APEX_CRASH_CHILD`. Panics on a thread named `main`, as Apex's UI thread is.
    #[test]
    #[allow(clippy::panic, reason = "the child raises a fatal panic on purpose")]
    fn ap_boot_10_child() {
        let Some(root) = std::env::var_os("APEX_CRASH_CHILD").map(PathBuf::from) else { return };
        install(root.join("logs"), "9.9.9");
        if std::env::var_os("APEX_CRASH_NOT_STARTED").is_none() {
            mark_started();
        }
        let (journal, _) = ap_files::session::SessionJournal::open(&root.join("journal")).unwrap();
        let journal = std::sync::Arc::new(journal);
        crate::persist::crash_flush(&journal);
        // Queued, not yet on disk: only the crash flush can put it there.
        journal.append_deferred(vec![ap_files::session::JournalEntry { op: "tabs".into(), ..Default::default() }]);
        let thread = std::thread::Builder::new().name("main".into()).spawn(|| panic!("fatal on purpose")).unwrap();
        thread.join().ok();
    }

    #[test]
    fn ap_boot_10_a_fatal_panic_logs_flushes_the_journal_and_shows_the_box() {
        if std::env::var_os("APEX_CRASH_CHILD").is_some() {
            return;
        }
        let root = std::env::temp_dir().join(format!("apex-crash-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();
        let box_file = root.join("box.txt");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["ap_boot_10_child", "--nocapture", "--test-threads=1"])
            .env("APEX_CRASH_CHILD", &root)
            .env(BOX_FILE_VARIABLE, &box_file)
            .output()
            .unwrap();
        assert!(status.status.success(), "{}", String::from_utf8_lossy(&status.stderr));
        // The log: context `fatal`, the message in it.
        let log = std::fs::read_dir(root.join("logs"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("crash-")))
            .expect("a crash log");
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.lines().next().unwrap().starts_with("Apex 9.9.9 · "), "{text}");
        assert!(text.lines().next().unwrap().ends_with(" · fatal"), "{text}");
        assert!(text.contains("fatal on purpose"));
        // The journal: what was queued reached the disk, and there is no `bye` (the next launch restores).
        let read = ap_files::session::SessionJournal::read(&std::fs::read_dir(root.join("journal")).unwrap().filter_map(Result::ok).map(|e| e.path()).find(|p| p.is_file()).unwrap()).unwrap();
        assert!(read.entries.iter().any(|e| e.op == "tabs"), "the queued entry was flushed");
        assert!(!read.ended_cleanly());
        // The box: the unrecoverable sentence, then this log's path.
        let shown = std::fs::read_to_string(&box_file).unwrap();
        assert_eq!(shown, fatal_text(true, Some(&log), &root.join("logs")));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn ap_boot_08_a_panic_before_the_window_says_apex_couldnt_start() {
        if std::env::var_os("APEX_CRASH_CHILD").is_some() {
            return;
        }
        let root = std::env::temp_dir().join(format!("apex-startup-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();
        let box_file = root.join("box.txt");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["ap_boot_10_child", "--nocapture", "--test-threads=1"])
            .env("APEX_CRASH_CHILD", &root)
            .env("APEX_CRASH_NOT_STARTED", "1")
            .env(BOX_FILE_VARIABLE, &box_file)
            .output()
            .unwrap();
        assert!(out.status.success());
        let log = std::fs::read_dir(root.join("logs")).unwrap().filter_map(Result::ok).next().expect("a crash log").path();
        assert!(std::fs::read_to_string(&log).unwrap().lines().next().unwrap().ends_with(" · startup, fatal"));
        let shown = std::fs::read_to_string(&box_file).unwrap();
        assert!(shown.starts_with("Apex couldn't start.

The details are in:
"), "{shown}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    #[allow(clippy::panic, reason = "the child raises a panic on purpose")]
    fn ap_boot_11_child() {
        let Some(root) = std::env::var_os("APEX_CRASH_CHILD").map(PathBuf::from) else { return };
        install(root.join("logs"), "9.9.9");
        mark_started();
        let thread = std::thread::Builder::new().name("worker".into()).spawn(|| background(|| panic!("task failed"))).unwrap();
        thread.join().ok();
    }

    #[test]
    fn ap_boot_11_an_unobserved_task_is_logged_and_shows_nothing() {
        if std::env::var_os("APEX_CRASH_CHILD").is_some() {
            return;
        }
        let root = std::env::temp_dir().join(format!("apex-unobserved-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();
        let box_file = root.join("box.txt");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["ap_boot_11_child", "--nocapture", "--test-threads=1"])
            .env("APEX_CRASH_CHILD", &root)
            .env(BOX_FILE_VARIABLE, &box_file)
            .output()
            .unwrap();
        assert!(out.status.success());
        let log = std::fs::read_dir(root.join("logs")).unwrap().filter_map(Result::ok).next().expect("a crash log").path();
        assert!(std::fs::read_to_string(log).unwrap().lines().next().unwrap().ends_with(" · unobserved task"));
        assert!(!box_file.exists(), "nothing is shown for an unobserved task");
        std::fs::remove_dir_all(&root).ok();
    }
}
