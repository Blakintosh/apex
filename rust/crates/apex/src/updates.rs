//! Apex's own update (AP-UPD): the `updates` crate's reducer held in one entity, its effects run as owned background
//! tasks, the once-a-day check, install on close or relaunch at exit, and What's new's notes (AP-UPD-20). The title-bar
//! chip, its flyout and the menu lines are in `chrome/updates_view.rs`.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use futures::StreamExt as _;
use titanium::prelude::*;
use updates::{AppUpdateIo, AppUpdater, Block, UpdateConfig, UpdateEffect, UpdateEvent, UpdateState};

use crate::guard::GuardedSpawn as _;

/// Apex's version, as the updater, What's new and About say it.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Set to a feed (a URL or a `file:` path), a dev or test run checks that and nothing else (AP-UPD-02).
pub const FEED_VARIABLE: &str = "BO3MT_UPDATE_FEED";

/// The old name of [`FEED_VARIABLE`], still read when that isn't set.
pub const LEGACY_FEED_VARIABLE: &str = "GSCODE_UPDATE_FEED";

/// The test feed: `BO3MT_UPDATE_FEED`, else `GSCODE_UPDATE_FEED`. An empty value counts as unset.
fn pick_feed(bo3mt: Option<String>, gscode: Option<String>) -> Option<String> {
    bo3mt.filter(|f| !f.is_empty()).or_else(|| gscode.filter(|f| !f.is_empty()))
}

/// The test feed this process was started with, if any.
pub fn test_feed() -> Option<String> {
    pick_feed(std::env::var(FEED_VARIABLE).ok(), std::env::var(LEGACY_FEED_VARIABLE).ok())
}

/// How long a check that takes this long says "Checking for updates…" in the status line (AP-UPD-08).
const SLOW_CHECK: Duration = Duration::from_millis(150);

/// Apex's identity as an updater: `bin/Apex.exe` in the release bundle, `updates.log` beside the crash logs.
pub fn config(logs: &std::path::Path) -> UpdateConfig {
    let mut config = UpdateConfig::new("apex", "Apex", "Blakintosh/apex", APP_VERSION, "bin/Apex.exe").with_log_folder(logs);
    // `UpdateConfig::new` reads only the old variable; the new one wins over it.
    config.feed_override = test_feed();
    // A test feed (`BO3MT_UPDATE_FEED=<x>.json`) keeps What's new off GitHub too: its notes are `<x>.notes.json`.
    config.notes_feed_override = config.feed_override.as_ref().map(|f| format!("{}.notes.json", f.trim_end_matches(".json")));
    config
}

/// What What's new shows (AP-SHELL-37, AP-UPD-20, AP-UPD-21).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Notes {
    #[default]
    Idle,
    Loading,
    Shown { blocks: Vec<Block>, url: String, https: bool },
    Failed(String),
}

pub enum UpdatesEvent {
    /// A line for the status bar (the palette's Check for updates).
    Status(SharedString),
    /// Install now worked: close, and the new version starts.
    Restart,
    /// The release notes arrived (or failed).
    Notes,
    /// A newer release was found: the menus close, so the title bar's control isn't under the cursor (AP-UPD-10).
    Found,
}

/// A check that is under way or a download is busy: Check now only shows that state (AP-UPD-07).
fn is_busy(state: UpdateState) -> bool {
    matches!(state, UpdateState::Checking | UpdateState::Downloading)
}

/// What the status bar says once a check that was asked for has taken over [`SLOW_CHECK`] (AP-UPD-08), or None.
fn slow_check_status(reporting: bool, state: UpdateState, result_text: String) -> Option<String> {
    (reporting && state == UpdateState::Checking).then_some(result_text)
}

impl EventEmitter<UpdatesEvent> for Updates {}

pub struct Updates {
    pub(crate) app: AppUpdater,
    io: Arc<AppUpdateIo>,
    task: Option<Task<()>>,
    report: Option<Task<()>>,
    reporting: bool,
    /// The title-bar flyout is open.
    pub(crate) open: bool,
    pub(crate) notes: Notes,
    /// When a check last finished (or the saved time of the daily one), for the status bar's version popover.
    pub(crate) last_checked: Option<DateTime<Local>>,
    notes_task: Option<Task<()>>,
}

impl Updates {
    pub fn new(io: Arc<AppUpdateIo>) -> Self {
        let app = AppUpdater::from_config(&io.config, io.blocked_reason());
        Updates { app, io, task: None, report: None, reporting: false, open: false, notes: Notes::Idle, last_checked: None, notes_task: None }
    }

    /// Once a day, after the first frame (AP-UPD-01). A dev or test run (its own data folder) never reaches the real
    /// feed by itself: it checks only a test feed. Check now still works by hand.
    pub fn boot_check(&mut self, test_run: bool, last: Option<&str>, cx: &mut Context<Self>) {
        if test_run && test_feed().is_none() {
            return;
        }
        let now = Utc::now();
        let last = last.and_then(parse_time);
        if self.last_checked.is_none() {
            self.last_checked = last.map(|t| t.with_timezone(&Local));
        }
        let Some(record) = updates::check_to_record(last, now) else { return };
        // Saved before checking, so a check that never finishes isn't retried on every start.
        if let Some(settings) = crate::persist::settings::get(cx) {
            let stamp = ap_files::settings::Timestamp::from_system_time(record.into());
            settings.update(cx, |s, _| s.save_now(|u| u.last_update_check_utc = Some(stamp)));
        }
        self.event(UpdateEvent::Check { user_asked: false }, cx);
    }

    /// Check now, and the palette's Check for updates (`report`: the outcome goes to the status bar).
    pub fn check_now(&mut self, report: bool, cx: &mut Context<Self>) {
        // A check while one is under way, downloading or waiting just shows that state (AP-UPD-07).
        if !is_busy(self.app.state()) {
            self.event(UpdateEvent::Check { user_asked: true }, cx);
        }
        if report {
            self.reporting = true;
            if self.app.state() == UpdateState::Checking {
                self.report = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SLOW_CHECK).await;
                    this.update(cx, |this, cx| {
                        if let Some(text) = slow_check_status(this.reporting, this.app.state(), this.app.result_text()) {
                            cx.emit(UpdatesEvent::Status(text.into()));
                        }
                    })
                    .ok();
                }));
            } else {
                self.finish_report(cx);
            }
        }
    }

    fn finish_report(&mut self, cx: &mut Context<Self>) {
        self.reporting = false;
        self.report = None;
        let text = self.app.result_text();
        if !text.is_empty() {
            cx.emit(UpdatesEvent::Status(text.into()));
        }
    }

    /// The flyout opened or closed; closing puts a failed download or install away (AP-UPD-18).
    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        if !open {
            self.event(UpdateEvent::Dismiss, cx);
        }
        cx.notify();
    }

    pub fn event(&mut self, event: UpdateEvent, cx: &mut Context<Self>) {
        let was_checking = self.app.state() == UpdateState::Checking;
        let (next, effects) = self.app.reduce(event);
        self.app = next;
        if was_checking && self.app.state() != UpdateState::Checking {
            self.last_checked = Some(Local::now());
        }
        for effect in effects {
            self.run(effect, cx);
        }
        if self.reporting && was_checking && self.app.state() != UpdateState::Checking {
            self.finish_report(cx);
        }
        if was_checking && self.app.state() == UpdateState::Downloading {
            cx.emit(UpdatesEvent::Found);
        }
        cx.notify();
    }

    fn run(&mut self, effect: UpdateEffect, cx: &mut Context<Self>) {
        let io = self.io.clone();
        match effect {
            UpdateEffect::RequestRestart => cx.emit(UpdatesEvent::Restart),
            // Exit effects run in `exit`, synchronously.
            UpdateEffect::SwapOnExit(_) | UpdateEffect::Relaunch => {}
            UpdateEffect::Log(line) => {
                // detach: one line appended to updates.log; nothing waits for it.
                cx.guarded_spawn(move || io.log(&line)).detach();
            }
            effect @ (UpdateEffect::Fetch | UpdateEffect::Download(_) | UpdateEffect::Swap(_)) => {
                let (tx, mut rx) = futures::channel::mpsc::unbounded();
                let work = cx.guarded_spawn(move || {
                    io.run(effect, &mut |event| {
                        tx.unbounded_send(event).ok();
                    });
                });
                self.task = Some(cx.spawn(async move |this, cx| {
                    while let Some(event) = rx.next().await {
                        if this.update(cx, |this, cx| this.event(event, cx)).is_err() {
                            break;
                        }
                    }
                    work.await;
                }));
            }
        }
    }

    /// At exit: an update set to install on close is swapped in, or the new version started after Install now
    /// (AP-UPD-16, AP-UPD-17).
    pub fn exit(&mut self) {
        let (next, effects) = self.app.reduce(UpdateEvent::Exit);
        self.app = next;
        for effect in effects {
            self.io.run(effect, &mut |_| {});
        }
    }

    // ── What's new ──────────────────────────────────────────────────────────────────────────────────────────────

    /// Reads this version's release notes off the UI thread; `Notes` is emitted when they are in.
    pub fn load_notes(&mut self, cx: &mut Context<Self>) {
        self.notes = Notes::Loading;
        let config = self.io.config.clone();
        let task = cx.guarded_spawn(move || updates::fetch_notes(&config, APP_VERSION));
        let config = self.io.config.clone();
        self.notes_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.notes = match result {
                    Some(Ok(notes)) => {
                        Notes::Shown { blocks: notes.blocks(&config), https: notes.has_https_url(), url: notes.url }
                    }
                    Some(Err(sentence)) => Notes::Failed(sentence),
                    None => Notes::Failed("GitHub couldn't be reached. Check your connection.".into()),
                };
                cx.emit(UpdatesEvent::Notes);
                cx.notify();
            })
            .ok();
        }));
    }

    /// The page to open for "All release notes on GitHub": the release's own when it is https, else the list.
    pub fn releases_page(&self) -> String {
        match &self.notes {
            Notes::Shown { url, https: true, .. } => url.clone(),
            _ => self.io.config.releases_page(),
        }
    }
}

/// The version popover's line: when the last check finished, in the user's local time.
pub fn last_checked_text(at: Option<DateTime<Local>>, now: DateTime<Local>) -> String {
    let Some(at) = at else { return "Not checked yet.".to_owned() };
    let time = at.format("%H:%M");
    match (now.date_naive() - at.date_naive()).num_days() {
        0 => format!("Last checked today at {time}."),
        1 => format!("Last checked yesterday at {time}."),
        _ => format!("Last checked {} at {time}.", at.format("%Y-%m-%d")),
    }
}

/// A saved check time (`2026-01-02T03:04:05.1234567Z`) as a date, or None when it isn't one.
fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text).ok().map(|t| t.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_upd_07_a_check_while_one_is_under_way_is_not_started_again() {
        assert!(is_busy(UpdateState::Checking));
        assert!(is_busy(UpdateState::Downloading));
        for idle in [UpdateState::Idle, UpdateState::UpToDate, UpdateState::CheckFailed, UpdateState::Ready] {
            assert!(!is_busy(idle), "{idle:?}");
        }
    }

    #[test]
    fn ap_upd_08_a_check_that_takes_over_150_ms_says_so_in_the_status_bar() {
        assert_eq!(SLOW_CHECK, Duration::from_millis(150));
        assert_eq!(
            slow_check_status(true, UpdateState::Checking, "Checking for updates…".into()).as_deref(),
            Some("Checking for updates…")
        );
        // Not asked from the palette, or already answered: nothing for the status bar.
        assert_eq!(slow_check_status(false, UpdateState::Checking, "Checking for updates…".into()), None);
        assert_eq!(slow_check_status(true, UpdateState::UpToDate, "You're up to date · 1.0.0".into()), None);
    }

    #[test]
    fn ap_upd_01_a_saved_time_with_ticks_reads_back() {
        let t = parse_time("2026-01-02T03:04:05.1234567Z").expect("a time");
        assert_eq!(t.timestamp(), 1_767_323_045);
        assert!(parse_time("yesterday").is_none());
    }

    #[test]
    fn ap_upd_01_the_check_is_due_once_a_day() {
        let now = parse_time("2026-01-03T00:00:00Z").expect("now");
        assert!(updates::check_to_record(None, now).is_some());
        assert!(updates::check_to_record(parse_time("2026-01-02T12:00:00Z"), now).is_none());
        assert!(updates::check_to_record(parse_time("2026-01-02T00:00:00Z"), now).is_some());
        // A saved time in the future counts as due.
        assert!(updates::check_to_record(parse_time("2026-02-01T00:00:00Z"), now).is_some());
    }

    #[test]
    fn ap_upd_config_names_apex() {
        let c = config(std::path::Path::new("logs"));
        assert_eq!(c.exe_bundle_path, "bin/Apex.exe");
        assert_eq!(c.repository, "Blakintosh/apex");
        assert_eq!(c.bundle_name("1.0.0"), "apex-1.0.0-win-x64.zip");
        assert_eq!(c.installer_name(), "apex-setup.exe");
    }

    #[test]
    fn ap_upd_20_whats_new_is_due_for_a_version_not_yet_shown() {
        assert!(updates::whats_new_due("1.0.0", None));
        assert!(updates::whats_new_due("1.0.0", Some("0.4.4")));
        assert!(!updates::whats_new_due("1.0.0", Some("1.0.0")));
        assert!(!updates::whats_new_due("0.0.0-dev", None));
    }

    fn some(s: &str) -> Option<String> {
        Some(s.to_owned())
    }

    #[test]
    fn ap_upd_02_the_feed_variable_is_bo3mt_update_feed_with_the_gscode_name_as_fallback() {
        assert_eq!(FEED_VARIABLE, "BO3MT_UPDATE_FEED");
        // The name `updates::UpdateConfig::new` itself reads.
        assert_eq!(LEGACY_FEED_VARIABLE, "GSCODE_UPDATE_FEED");
    }

    #[test]
    fn ap_upd_02_bo3mt_update_feed_alone_is_the_feed() {
        assert_eq!(pick_feed(some("file:///C:/new.json"), None), some("file:///C:/new.json"));
    }

    #[test]
    fn ap_upd_02_gscode_update_feed_alone_is_still_the_feed() {
        assert_eq!(pick_feed(None, some("file:///C:/old.json")), some("file:///C:/old.json"));
    }

    #[test]
    fn ap_upd_02_bo3mt_update_feed_wins_over_gscode_update_feed() {
        assert_eq!(pick_feed(some("file:///C:/new.json"), some("file:///C:/old.json")), some("file:///C:/new.json"));
    }

    #[test]
    fn ap_upd_02_an_empty_feed_variable_counts_as_unset() {
        assert_eq!(pick_feed(some(""), some("file:///C:/old.json")), some("file:///C:/old.json"));
        assert_eq!(pick_feed(some("file:///C:/new.json"), some("")), some("file:///C:/new.json"));
        assert_eq!(pick_feed(some(""), some("")), None);
        assert_eq!(pick_feed(None, None), None);
    }
}
