//! The session journal for the app (C# `MainViewModel.Session.cs`; AP-SESS, AP-SAVE-28/29): opened per install at
//! startup, last session put back, every edit journaled within 250 ms of the first one waiting (the timer isn't
//! restarted by later edits), compacted past 8 MiB and after every save, `bye` on a clean close, flushed on a crash.
//! What goes in a record is [`super::journal_map`]; the replay is [`super::restore`].

use std::path::PathBuf;
use std::sync::Arc;

use ap_files::session::{COMPACT_ABOVE, JournalEntry, OpenError, ReadResult, SessionEnv, SessionJournal, WRITE_DELAY, journal_dir, key_for};
use futures::StreamExt as _;
use titanium::prelude::*;

use super::alerts::AlertAction;
use super::flow::{self, FlushTimer};
use super::journal_map::{self, Journaled};
use super::{Persist, PersistEvent, restore};
use crate::guard::GuardedSpawn as _;

#[derive(Default)]
pub struct SessionState {
    pub journal: Option<Arc<SessionJournal>>,
    key: String,
    /// Records last session left that couldn't apply: kept in every rewrite until a launch can apply them.
    pub unapplied: Vec<JournalEntry>,
    journaled: Journaled,
    /// A flush is waiting for its 250 ms.
    scheduled: FlushTimer,
    timer: Option<Task<()>>,
    opening: Option<Task<()>>,
    /// The journal being opened ahead of the load's end ([`Persist::open_session_ahead`]), and whose it is.
    ahead: Option<(String, Task<Option<Opened>>)>,
    said: Option<Task<()>>,
    failures: Option<Task<()>>,
}

/// Why changes made in this window aren't kept, as the notice says it. 0.4.4 said "Another Apex window has this
/// install's session open" for every failure, a folder it couldn't create included.
pub fn open_failure_text(e: &OpenError) -> String {
    match e {
        OpenError::InUse(_) => e.to_string(),
        OpenError::Io(_) => "Apex couldn't open its session file, so changes made here aren't kept after closing.".to_owned(),
    }
}

/// The notice for a journal that wouldn't open: its text and its detail (the reason). Informational, not an error
/// (AP-SESS-03).
pub fn open_failure_alert(e: &OpenError) -> (String, String) {
    (open_failure_text(e), e.io_error().to_string())
}

pub const WRITE_FAILED: &str = "Apex couldn't write its session file, so changes from now on aren't kept after closing.";

enum Opened {
    Journal(SessionJournal, ReadResult),
    Failed(String, String),
    /// No sessions folder (mock data with no override, or no local app data).
    None,
}

impl Persist {
    /// True while changes are kept on disk, so closing loses nothing (AP-SESS-10).
    pub fn is_session_kept(&self) -> bool {
        self.session.journal.as_ref().is_some_and(|j| j.is_healthy())
    }

    fn head(&self) -> JournalEntry {
        JournalEntry::head(self.session.key.clone())
    }

    /// Opens (and reads) a journal off the UI thread.
    fn open_journal(key: String, cx: &mut Context<Self>) -> Task<Option<Opened>> {
        cx.guarded_spawn(move || {
            let Some(sessions) = SessionEnv::from_system().root() else { return Opened::None };
            match SessionJournal::open(&journal_dir(&sessions, &key)) {
                Ok((journal, previous)) => Opened::Journal(journal, previous),
                Err(e) => {
                    let (text, detail) = open_failure_alert(&e);
                    Opened::Failed(text, detail)
                }
            }
        })
    }

    /// The install is found but still loading: its journal is opened and read now, so that last session's tabs don't
    /// wait for it once the assets are in ([`Persist::open_session`] takes it from here).
    pub(crate) fn open_session_ahead(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        let key = key_for(root.as_deref());
        if self.session.journal.is_some() || self.session.ahead.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        self.session.ahead = Some((key.clone(), Self::open_journal(key, cx)));
    }

    /// Opens this install's journal off the UI thread, then puts last session back (AP-SESS-01, 03, 09).
    pub(super) fn open_session(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        let key = key_for(root.as_deref());
        self.session.key = key.clone();
        // One opened ahead for another install (the load found a different one) is let go: dropping it closes it.
        let mut work = match self.session.ahead.take() {
            Some((ahead, work)) if ahead == key => work,
            _ => Self::open_journal(key, cx),
        };
        // Already read (it was opened ahead): last session goes back now, in this turn, not after the frame that
        // draws the loaded install.
        if let Some(opened) = futures::FutureExt::now_or_never(&mut work) {
            return self.session_opened(opened, cx);
        }
        self.session.opening = Some(cx.spawn(async move |this, cx| {
            let opened = work.await;
            this.update(cx, |p, cx| p.guard(cx, |p, cx| p.session_opened(opened, cx))).ok();
        }));
    }

    fn session_opened(&mut self, opened: Option<Opened>, cx: &mut Context<Self>) {
        crate::clock::mark("session: journal read");
        let (journal, previous) = match opened {
            Some(Opened::Journal(journal, previous)) => (Arc::new(journal), previous),
            Some(Opened::Failed(text, detail)) => return self.alert(text, detail, false, None, cx),
            Some(Opened::None) | None => return,
        };
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<String>();
        journal.on_write_failed(move |e| {
            tx.unbounded_send(e.to_string()).ok();
        });
        self.session.failures = Some(cx.spawn(async move |this, cx| {
            if let Some(detail) = rx.next().await {
                this.update(cx, |p, cx| {
                    p.alert(WRITE_FAILED.into(), detail, true, None, cx);
                    cx.notify();
                })
                .ok();
            }
        }));
        crash_flush(&journal);
        self.session.journal = Some(journal.clone());
        if previous.entries.is_empty() {
            journal.append(vec![self.head()]);
            let tabs = self.tabs_entry(cx);
            if let Some(document) = &self.document {
                self.session.journaled.reset(&document.read(cx).store, tabs);
            }
            return;
        }
        self.restore_session(&previous, cx);
    }

    /// Puts the previous run's session back, rewrites the journal compactly, reopens its tabs, and says what happened.
    fn restore_session(&mut self, previous: &ReadResult, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        let restored = document.update(cx, |d, cx| {
            let r = restore::replay(&mut d.store, &previous.entries);
            cx.notify();
            r
        });
        self.session.unapplied = restored.unapplied.clone();
        // What replay changed is last session's, not news for Radiant.
        self.radiant_prime(cx);
        self.drain_store_events(cx);
        self.rewrite_journal(cx);
        if let Some(tabs) = &restored.tabs {
            let (open, active) = flow::resolve_tabs(&document.read(cx).store, tabs);
            if !open.is_empty() {
                cx.emit(PersistEvent::OpenTabs { tabs: open, active });
            }
        }
        let count = document.read(cx).store.session_change_count();
        if let Some(line) = restore::restored_line(count, previous.ended_cleanly()) {
            // Said once the reopened tabs have drawn, so their own lines (a probe build's "Opened …") don't hide it.
            self.session.said = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                this.update(cx, |p, cx| p.note(line, cx)).ok();
            }));
        }
        if let Some((text, detail, review)) = restore::restore_notice(&restored) {
            self.alert(text, detail, false, review.then_some(AlertAction::Review), cx);
        }
    }

    /// The store changed: journal it within 250 ms of now (not restarted by later changes).
    pub(super) fn schedule_flush(&mut self, cx: &mut Context<Self>) {
        if self.session.journal.is_none() || !self.session.scheduled.request() {
            return;
        }
        self.session.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WRITE_DELAY).await;
            this.update(cx, |p, cx| p.guard(cx, |p, cx| p.flush_journal(cx))).ok();
        }));
    }

    /// Queues everything not yet journaled (the disk write is the journal's writer's).
    pub(super) fn flush_journal(&mut self, cx: &mut Context<Self>) {
        self.session.scheduled.fired();
        let (Some(journal), Some(document)) = (self.session.journal.clone(), self.document.clone()) else { return };
        let tabs = self.tabs_entry(cx);
        let (head, store) = (self.head(), &document.read(cx).store);
        flow::flush_step(&journal, &mut self.session.journaled, store, head, &self.session.unapplied, tabs, COMPACT_ABOVE);
    }

    /// Rewrites the journal as the session stands (after a restore, a save, a discard, an undone op, or past 8 MiB).
    pub(super) fn rewrite_journal(&mut self, cx: &mut Context<Self>) {
        self.session.scheduled.fired();
        let (Some(journal), Some(document)) = (self.session.journal.clone(), self.document.clone()) else { return };
        let tabs = self.tabs_entry(cx);
        let (head, store) = (self.head(), &document.read(cx).store);
        flow::rewrite(&journal, &mut self.session.journaled, store, head, &self.session.unapplied, tabs);
    }

    fn tabs_entry(&self, cx: &App) -> JournalEntry {
        match &self.document {
            Some(d) => journal_map::tabs_entry(&d.read(cx).store, &self.bench.tabs, self.bench.active),
            None => JournalEntry::new(ap_files::session::OP_TABS),
        }
    }

    /// A clean close: what's waiting, then `bye`, waiting up to 3 s for the disk (AP-SESS-08).
    pub(super) fn close_session(&mut self, cx: &mut Context<Self>) {
        self.session.scheduled.fired();
        let (Some(journal), Some(document)) = (self.session.journal.take(), self.document.clone()) else { return };
        let tabs = self.tabs_entry(cx);
        let (head, store) = (self.head(), &document.read(cx).store);
        flow::finish(&journal, &mut self.session.journaled, store, head, &self.session.unapplied, tabs);
    }
}

/// A panic flushes what the journal has queued (2 s at most) before the process goes, without a `bye`, so the next
/// launch says Apex closed unexpectedly and puts the session back (C# `CrashGuard.FlushSession`).
pub(crate) fn crash_flush(journal: &Arc<SessionJournal>) {
    let journal = Arc::downgrade(journal);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(journal) = journal.upgrade() {
            journal.flush_for_crash();
        }
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_sess_03_another_window_notice_carries_the_reason_as_its_detail() {
        let e = OpenError::InUse(std::io::Error::other("sharing violation"));
        let (text, detail) = open_failure_alert(&e);
        assert!(text.starts_with("Another Apex window has this install's session open"));
        assert_eq!(detail, "sharing violation");
    }

    #[test]
    fn ap_sess_10_a_write_failure_says_changes_are_no_longer_kept() {
        assert_eq!(
            WRITE_FAILED,
            "Apex couldn't write its session file, so changes from now on aren't kept after closing."
        );
    }

    #[test]
    fn ap_sess_fix_a_folder_apex_cannot_write_is_not_called_another_window() {
        let in_use = OpenError::InUse(std::io::Error::other("sharing violation"));
        assert_eq!(
            open_failure_text(&in_use),
            "Another Apex window has this install's session open, so changes made here aren't kept after closing."
        );
        let io = OpenError::Io(std::io::Error::other("access denied"));
        assert_eq!(
            open_failure_text(&io),
            "Apex couldn't open its session file, so changes made here aren't kept after closing."
        );
    }
}
