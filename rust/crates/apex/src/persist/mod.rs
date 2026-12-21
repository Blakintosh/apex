//! Apex's persistence, wired into the window: Save all and its conflict dialog, Restore previous version and Discard
//! all ([`save`], [`conflicts`]), the session journal that keeps unsaved edits across restarts ([`session`],
//! [`journal_map`], [`restore`]), the GDT watcher ([`watch`]), Radiant sync ([`radiant`]), `ui.json` ([`settings`]),
//! and what they say: the status line, the banners ([`alerts`]) and the top row's session chip and Save button.
//!
//! One entity, [`Persist`], made by the workbench. It follows the document (every store change schedules the journal
//! and Radiant; the store's events close tabs and move recents) and the workbench (tabs, the active asset, the
//! Inspector), and tells the workbench what to do through [`PersistEvent`].

mod alerts;
mod chip;
mod conflicts;
mod extensions;
mod flow;
mod journal_map;
mod radiant;
mod restore;
mod save;
mod save_text;
mod session;
pub mod settings;
#[cfg(test)]
pub(crate) mod test_store;
mod watch;

use std::collections::HashMap;
use std::time::Duration;

use ap_model::record::RecordId;
use ap_model::store::StoreEvent;
use titanium::prelude::*;

#[cfg(test)]
pub use alerts::Alerts;
pub use alerts::AlertAction;
/// "a and b", "a, b and 2 more": how a list of names reads in a line.
pub(crate) use save_text::names as name_list;
#[cfg(test)]
pub(crate) use session::crash_flush;

use crate::commands::Command;
use crate::document::Document;

/// What the workbench is asked to do.
#[derive(Clone, Debug)]
pub enum PersistEvent {
    /// A status line that clears itself (AP-SHELL-10).
    Note(SharedString),
    /// A progress line that stays until the next line ("Saving…").
    Progress(SharedString),
    /// An error banner went up: a progress line it makes untrue goes (AP-SHELL-10).
    ClearProgress,
    /// Reopen last session's tabs (AP-SESS-12).
    OpenTabs { tabs: Vec<(RecordId, bool)>, active: Option<RecordId> },
    /// These assets left the session: close their tabs.
    Close(Vec<RecordId>),
    /// List the changed assets (the chip, Review).
    ShowChanged,
    /// One or more `.gdt` files changed on disk or were saved; invalidate preview disk caches (`reload` also refreshes
    /// visible previews for external changes).
    DiskGdtsChanged { reload: bool },
}

impl EventEmitter<PersistEvent> for Persist {}

/// What of the workbench the session keeps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BenchState {
    pub tabs: Vec<(RecordId, bool)>,
    pub active: Option<usize>,
    pub inspector: bool,
}

impl BenchState {
    fn active_id(&self) -> Option<RecordId> {
        self.active.and_then(|i| self.tabs.get(i)).map(|t| t.0)
    }
}

/// An asset made active goes first in Recent (AP-SET-13); a shipped one never does (AP-LIB-12). True when it did.
fn record_recent(d: &mut Document, id: RecordId) -> bool {
    if d.store.is_stock(id) {
        return false;
    }
    let rec = d.store.record(id);
    let (name, gdt) = (rec.name().to_owned(), d.store.gdt(rec.gdt()).name().to_owned());
    // With its GDT: an asset of the same name in another GDT is a recent of its own (Ctrl+E opens the one opened).
    d.nav.add_recent_in(&name, &gdt);
    true
}

pub struct Persist {
    document: Option<Entity<Document>>,
    bench: BenchState,
    revision: u64,
    save: save::SaveState,
    conflicts: Option<conflicts::ConflictState>,
    session: session::SessionState,
    watch: watch::WatchState,
    radiant: radiant::RadiantState,
    alerts: alerts::Alerts,
    alert_timers: HashMap<u64, Task<()>>,
    /// The user chose to close and lose an unkeepable session.
    allow_close: bool,
    _subscriptions: Vec<Subscription>,
}

impl Persist {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            // The window reopens where it was (AP-WIN-12); writes are debounced.
            cx.observe_window_bounds(window, |_, window, cx| {
                let now = settings::saved_placement(placement(window));
                if let Some(s) = settings::get(cx) {
                    s.update(cx, |s, _| s.update(|u| u.main_window = Some(now)));
                }
            }),
        ];
        // Settings, the journal and the watcher are closed by `exit.rs`, in 0.4.4's order (AP-BOOT-21).
        let this = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |p, cx| p.may_close(window, cx)).unwrap_or(true)
        });
        Persist {
            document: None,
            bench: BenchState::default(),
            revision: 0,
            save: save::SaveState::default(),
            conflicts: None,
            session: session::SessionState::default(),
            watch: watch::WatchState::default(),
            radiant: radiant::RadiantState::default(),
            alerts: alerts::Alerts::default(),
            alert_timers: HashMap::new(),
            allow_close: false,
            _subscriptions: subscriptions,
        }
    }

    /// The install is loaded: open its journal (and put last session back), watch its GDTs, start Radiant sync.
    pub fn attach(&mut self, document: Entity<Document>, cx: &mut Context<Self>) {
        let (root, enc, paths) = {
            let d = document.read(cx);
            let paths: Vec<std::path::PathBuf> = d.store.gdts().filter_map(|(_, g)| g.path().map(Into::into)).collect();
            (d.root.clone(), d.store.encoding(), paths)
        };
        self.revision = document.read(cx).store.revision();
        let saved = settings::snapshot(cx);
        document.update(cx, |d, _| settings::seed_nav(&mut d.nav, &saved));
        self._subscriptions.push(cx.observe(&document, |p, _, cx| p.document_changed(cx)));
        self.document = Some(document);
        self.save.service = save::service(enc);
        // The extensions' startup banners (AP-EXT-03, AP-EXT-17, AP-SAVE-17).
        self.report_extensions(cx);
        let Some(root) = root else {
            // Sample data keeps its session under the `mock` key (AP-SESS-01); there are no GDTs to watch or save.
            self.open_session(None, cx);
            return;
        };
        // The stamps a save expects carry each file's last-write time, as the load saw it.
        let times = crate::guard::GuardedSpawn::guarded_spawn(&**cx, move || ap_files::sources::last_writes(&paths));
        self.save.running = Some(cx.spawn(async move |this, cx| {
            if let Some(times) = times.await {
                this.update(cx, |p, _| {
                    for (path, t) in times {
                        p.save.last_write.entry(path).or_insert(t);
                    }
                })
                .ok();
            }
        }));
        self.start_radiant(&root, cx);
        self.start_watcher(root.clone(), enc, cx);
        self.open_session(Some(root), cx);
    }

    fn document_changed(&mut self, cx: &mut Context<Self>) {
        self.drain_store_events(cx);
        let Some(document) = &self.document else { return };
        // Recents and pins are kept in `ui.json` as the Explorer keeps them (AP-SET-13, AP-BRW-13).
        let nav = document.read(cx).nav.clone();
        if let Some(s) = settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| settings::keep_nav(u, &nav, crate::clock::wall_now())));
        }
        let revision = document.read(cx).store.revision();
        if revision != self.revision {
            self.revision = revision;
            self.schedule_flush(cx);
            self.schedule_radiant(cx);
            cx.notify();
        }
    }

    /// What views holding names must follow: removed assets' tabs close, renamed ones' pins and recents move.
    fn drain_store_events(&mut self, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        let events = document.update(cx, |d, _| d.store.take_events());
        let mut closed = Vec::new();
        for e in events {
            match e {
                StoreEvent::Removed { record } => closed.push(record),
                StoreEvent::Renamed { from, to, .. } => {
                    document.update(cx, |d, _| d.nav.rename(&from, &to));
                    if let Some(s) = settings::get(cx) {
                        s.update(cx, |s, _| s.update(|u| settings::follow_rename(u, &from, &to)));
                    }
                }
                StoreEvent::Restored { .. } | StoreEvent::GdtRemoved { .. } => {}
            }
        }
        if !closed.is_empty() {
            cx.emit(PersistEvent::Close(closed));
        }
    }

    /// The workbench changed: tabs are journaled, an asset made active goes first in Recent, the Inspector's
    /// visibility is kept.
    pub fn bench_changed(&mut self, state: BenchState, cx: &mut Context<Self>) {
        if state == self.bench {
            return;
        }
        let opened = state.active_id().filter(|id| Some(*id) != self.bench.active_id());
        let inspector = (state.inspector != self.bench.inspector).then_some(state.inspector);
        self.bench = state;
        self.schedule_flush(cx);
        if let (Some(id), Some(document)) = (opened, self.document.clone()) {
            document.update(cx, |d, cx| {
                if record_recent(d, id) {
                    cx.notify();
                }
            });
        }
        if let (Some(shown), Some(s)) = (inspector, settings::get(cx)) {
            s.update(cx, |s, _| s.update(|u| u.inspector_visible = shown));
        }
    }

    /// Tells the document whether a save is running, so the editors' undo and redo wait for it too (AP-BRW-43).
    fn sync_save_flag(&self, cx: &mut Context<Self>) {
        let running = self.is_save_running();
        if let Some(document) = &self.document {
            document.update(cx, |d, _| d.save_running = running);
        }
    }

    /// Runs `work`; a panic Apex can recover from is logged, reported in a banner, and the app goes on (AP-BOOT-09).
    pub(crate) fn guard(&mut self, cx: &mut Context<Self>, work: impl FnOnce(&mut Self, &mut Context<Self>)) {
        if let Err(failure) = crate::chrome::crash::guarded(|| work(self, cx)) {
            self.recovered(&failure, cx);
        }
    }

    /// A recovered failure's banner (AP-BOOT-13): the command that ran in the last two seconds, else the area the
    /// stack came from, else a plain line; its tooltip has the panic and the log; the button shows the log.
    pub(crate) fn recovered(&mut self, failure: &crate::chrome::crash::Failure, cx: &mut Context<Self>) {
        let recent = crate::chrome::crash::recent_command_name();
        let (text, detail) = crate::chrome::crash::recovered_banner(failure, recent.as_deref(), self.is_session_kept());
        self.alert(text, detail, true, failure.log.is_some().then_some(AlertAction::ShowLog), cx);
    }

    fn active_record(&self) -> Option<RecordId> {
        self.bench.active_id()
    }

    /// Runs the commands this owns; true when it did. A theme choice is noted (the workbench applies it).
    pub fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match command {
            Command::SaveAll => self.save_all(Vec::new(), window, cx),
            Command::RestorePrevious => self.restore_previous(window, cx),
            Command::DiscardAll => self.discard_all(window, cx),
            Command::SyncWithRadiant => self.toggle_radiant(cx),
            _ => {
                if let (Some(name), Some(s)) = (settings::theme_name(command), settings::get(cx)) {
                    s.update(cx, |s, _| s.update(|u| u.theme = name.to_owned()));
                    if let Err(error) = titanium::theme::publish_choice(name, cx) {
                        self.note(format!("Theme changed locally. Couldn’t sync with Blackbird. {error}"), cx);
                    }
                }
                return false;
            }
        }
        true
    }

    // ── What it says ────────────────────────────────────────────────────────────────────────────────────────────

    fn note(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        cx.emit(PersistEvent::Note(text.into()));
    }

    /// A notice banner (neutral, goes after a few seconds) for what the app has to say that isn't an error.
    pub fn notice(&mut self, text: String, cx: &mut Context<Self>) {
        self.alert(text, String::new(), false, None, cx);
    }

    /// A banner with a button, from outside the persistence code (a recovered failure, the decimal-comma warning).
    pub(crate) fn banner(&mut self, text: String, detail: String, error: bool, action: Option<AlertAction>, cx: &mut Context<Self>) {
        self.alert(text, detail, error, action, cx);
    }

    fn alert(&mut self, text: String, detail: String, error: bool, action: Option<AlertAction>, cx: &mut Context<Self>) {
        let id = self.alerts.push(text, detail, error, action);
        // Banners the stack dropped lose their timers.
        let live: Vec<u64> = self.alerts.items.iter().map(|a| a.id).collect();
        self.alert_timers.retain(|k, _| live.contains(k));
        if error {
            cx.emit(PersistEvent::ClearProgress);
        } else {
            self.start_expiry(id, cx);
        }
        cx.notify();
    }

    /// A notice's countdown (AP-SHELL-11): a fresh 8 s each time it starts.
    fn start_expiry(&mut self, id: u64, cx: &mut Context<Self>) {
        self.alert_timers.insert(
            id,
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(alerts::NOTICE_SECONDS)).await;
                this.update(cx, |p, cx| {
                    p.alerts.dismiss(id);
                    p.alert_timers.remove(&id);
                    cx.notify();
                })
                .ok();
            }),
        );
    }

    /// The pointer or keyboard is on a banner (or left it): a notice being read doesn't go from under the reader.
    pub(crate) fn hold_alert(&mut self, id: u64, held: bool, cx: &mut Context<Self>) {
        if !self.alerts.is_notice(id) {
            return;
        }
        if held {
            self.alert_timers.remove(&id);
        } else {
            self.start_expiry(id, cx);
        }
    }

    /// Whether any banner is up.
    pub(crate) fn has_alerts(&self) -> bool {
        self.alerts.top().is_some()
    }

    /// Esc: the newest banner goes (AP-DOCK-10). True when there was one.
    pub(crate) fn dismiss_top_alert(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.alerts.top() else { return false };
        self.alerts.dismiss(id);
        self.alert_timers.remove(&id);
        cx.notify();
        true
    }

    fn alert_action(&mut self, id: u64, action: Option<AlertAction>, window: &mut Window, cx: &mut Context<Self>) {
        // Retry while a save runs would do nothing: the banner stays for when that save is done.
        if action == Some(AlertAction::RetrySave) && self.is_save_running() {
            self.note(flow::RETRY_WAITS, cx);
            return;
        }
        self.alerts.dismiss(id);
        self.alert_timers.remove(&id);
        match action {
            Some(AlertAction::RetrySave) => self.save_all(Vec::new(), window, cx),
            Some(AlertAction::Review) => cx.emit(PersistEvent::ShowChanged),
            Some(action @ (AlertAction::ShowLog | AlertAction::OpenRegionSettings)) => crate::chrome::run_alert(action, cx),
            None => {}
        }
        cx.notify();
    }

    /// The banners to float over the foot of the editor column, newest first.
    pub fn render_alerts(this: &Entity<Self>, cx: &App) -> Vec<AnyElement> {
        let (target, holder) = (this.clone(), this.clone());
        alerts::render(
            &this.read(cx).alerts,
            move |id, action, window, cx| {
                target.update(cx, |p, cx| p.alert_action(id, action, window, cx));
            },
            move |id, held, _, cx| holder.update(cx, |p, cx| p.hold_alert(id, held, cx)),
        )
    }

    /// The top row's session chip (AP-SHELL-18), or nothing while there is nothing to say: with changes, the amber
    /// "N unsaved" (it lists the changed assets) and Save, one split control; just after a save completed, "Saved"
    /// with a check.
    pub fn render_title(this: &Entity<Self>, cx: &App) -> Option<AnyElement> {
        let p = this.read(cx);
        let count = p.document.as_ref().map_or(0, |d| d.read(cx).store.session_change_count());
        match chip::chip(count, p.save.saved_recently) {
            chip::ChipView::Hidden => None,
            // A status, not a button: with no handler the chip reads as unavailable to assistive technology, and its
            // words stay quiet beside the positive check.
            chip::ChipView::Saved => Some(
                UpdateChip::new("session-chip", chip::SAVED_LABEL)
                    .glyph(Icon::Check, Some(Intent::Positive))
                    .tooltip(chip::SAVED_TIP)
                    .into_any_element(),
            ),
            chip::ChipView::Unsaved { label } => {
                let show = this.clone();
                let chip = UpdateChip::new("session-chip", label)
                    .glyph(Icon::Dot, Some(Intent::Caution))
                    .tooltip(flow::chip_tip(p.is_session_kept()))
                    .on_click(move |_, cx| show.update(cx, |_, cx| cx.emit(PersistEvent::ShowChanged)));
                let save = this.clone();
                let mut button = Button::new("title-save", "Save")
                    .kind(ButtonKind::Primary)
                    .size(ControlSize::Compact)
                    .tooltip("Save all (Ctrl+S)")
                    .on_click(move |_, window, cx| save.update(cx, |p, cx| p.save_all(Vec::new(), window, cx)));
                if p.is_save_running() {
                    button = button.disabled("Saving…");
                }
                // The chip and Save read as one control: the same 24 px, centred on one line, a hair apart.
                Some(hstack().gap(Space::S0_5).align(Align::Center).child(chip).child(button).into_any_element())
            }
        }
    }

    // ── Closing (AP-SHELL-32, AP-SESS-13) ──────────────────────────────────────────────────────────────────────

    /// Whether the window may close now: always while the session is kept on disk (or there's nothing to lose);
    /// otherwise it asks first.
    pub(crate) fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.flush_journal(cx);
        let stock_writing = crate::stock::Stock::get(cx).is_some_and(|s| s.read(cx).library.is_writing());
        let count = self.document.as_ref().map_or(0, |d| d.read(cx).store.session_change_count());
        match flow::close_verdict(self.allow_close, stock_writing, count, self.is_session_kept()) {
            flow::CloseVerdict::Close => true,
            flow::CloseVerdict::StockWriting => {
                let this = cx.entity().downgrade();
                titanium::overlay::confirm(
                    window,
                    cx,
                    flow::STOCK_TITLE,
                    flow::STOCK_BODY,
                    Verb::new(flow::STOCK_VERB),
                    false,
                    move |window, cx| {
                        this.update(cx, |p, _| p.allow_close = true).ok();
                        window.remove_window();
                    },
                );
                false
            }
            flow::CloseVerdict::LoseEdits(body) => {
                let this = cx.entity().downgrade();
                titanium::overlay::confirm(
                    window,
                    cx,
                    flow::LOSE_TITLE,
                    body,
                    Verb::new(flow::LOSE_VERB),
                    true,
                    move |window, cx| {
                        this.update(cx, |p, _| p.allow_close = true).ok();
                        window.remove_window();
                    },
                );
                false
            }
        }
    }

    /// Exit: the settings go to disk now (C# `FlushSettings`).
    pub(crate) fn exit_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = settings::get(cx) {
            s.read(cx).flush();
        }
    }

    /// Exit: what the journal holds reaches the disk, then `bye`, within 3 s (C# `FlushSessionToDisk(closing: true)`).
    pub(crate) fn exit_journal(&mut self, cx: &mut Context<Self>) {
        self.close_session(cx);
    }

    /// Exit: the live watcher stops.
    pub(crate) fn exit_watcher(&mut self) {
        self.watch = watch::WatchState::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_set_13_a_shipped_asset_is_never_a_recent() {
        let mut d = Document::new(test_store::store());
        let gun = d.store.find("gun").unwrap();
        let stock = d.store.stock_record("WEAPON", "ar_stock", "bulletweapon");
        assert!(d.store.is_stock(stock));
        assert!(record_recent(&mut d, gun));
        assert!(!record_recent(&mut d, stock), "the tab opened a shipped asset");
        assert_eq!(d.nav.recent, vec!["gun".to_owned()]);
        let nade = d.store.find("nade").unwrap();
        assert!(record_recent(&mut d, nade));
        assert_eq!(d.nav.recent, vec!["nade".to_owned(), "gun".to_owned()]);
    }
}
