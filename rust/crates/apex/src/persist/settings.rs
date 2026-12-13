//! `ui.json` for the app (AP-SET): loaded once before the window opens (its placement and theme come from it), held
//! as one entity every part reads, changed through [`Settings::update`] (debounced, AP-SET-04) or
//! [`Settings::save_now`] (AP-SET-05), and flushed when Apex closes (AP-SET-06). The file handling (atomic writes,
//! the backup, a locked or damaged file) is `ap_files::settings`.
//!
//! Wired so far: the theme choice, the Inspector's visibility, recents (following renames), pinned assets and GDTs
//! following renames, the remembered install root, Sync with Radiant and the main window's placement (AP-WIN-12).
//! Everything else in the file is kept as it was read and written back unchanged.

use std::sync::Arc;

use ap_files::settings::{DataEnv, SettingsStore, Timestamp, UiSettings, WindowPlacement as SavedPlacement};
use ap_files::ThreadWaiter;
use ap_gdt::edits::eq_ignore_case;
use titanium::actions::gpui::Global;
use titanium::prelude::*;

use crate::commands::Command;
use crate::explorer::Grouping;

pub struct Settings {
    /// `None` when the writer couldn't start: defaults, and nothing is written.
    store: Option<SettingsStore>,
    now: Arc<UiSettings>,
}

struct SettingsGlobal(Entity<Settings>);

impl Global for SettingsGlobal {}

/// `ui.json` as read, and the store that writes it.
type Opened = (Option<SettingsStore>, Arc<UiSettings>);

thread_local! {
    /// What [`open_early`] read, until [`load`] takes it (both on the main thread).
    static OPENED: std::cell::RefCell<Option<Opened>> = const { std::cell::RefCell::new(None) };
}

fn open() -> Opened {
    let folders = DataEnv::from_system().folders();
    let store = SettingsStore::open(folders.as_ref(), crate::clock::wall_now(), &ThreadWaiter).ok();
    let now = Arc::new(store.as_ref().map(|s| s.settings().clone()).unwrap_or_default());
    (store, now)
}

/// Reads `ui.json` before the app exists, so the install can start loading while GPUI starts (`main`): the settings
/// as read. [`load`] then makes these the app's settings rather than reading the file again.
pub fn open_early() -> Arc<UiSettings> {
    let opened = open();
    let now = opened.1.clone();
    OPENED.with(|o| *o.borrow_mut() = Some(opened));
    now
}

/// Loads `ui.json` (or defaults: AP-SET-02, a run that keeps nothing: AP-SET-03) and makes it the app's settings.
pub fn load(cx: &mut App) -> Entity<Settings> {
    let (store, now) = OPENED.with(|o| o.borrow_mut().take()).unwrap_or_else(open);
    let entity = cx.new(|_| Settings { store, now });
    cx.set_global(SettingsGlobal(entity.clone()));
    entity
}

/// The app's settings, when loaded (always, once `main` has run).
pub fn get(cx: &App) -> Option<Entity<Settings>> {
    cx.try_global::<SettingsGlobal>().map(|g| g.0.clone())
}

/// A snapshot of the settings as they are now.
pub fn snapshot(cx: &App) -> Arc<UiSettings> {
    get(cx).map_or_else(|| Arc::new(UiSettings::default()), |s| s.read(cx).now.clone())
}

impl Settings {
    /// Changes the settings; written a second after the last change.
    pub fn update(&mut self, change: impl FnOnce(&mut UiSettings)) {
        let mut next = (*self.now).clone();
        change(&mut next);
        if next != *self.now {
            self.now = Arc::new(next);
            if let Some(store) = &self.store {
                store.submit(self.now.clone());
            }
        }
    }

    /// Changes the settings and writes them now (the install root, Sync with Radiant, the stock helper path…).
    pub fn save_now(&mut self, change: impl FnOnce(&mut UiSettings)) {
        let mut next = (*self.now).clone();
        change(&mut next);
        self.now = Arc::new(next);
        if let Some(store) = &self.store {
            let _blocked_or_failed = store.save_now(self.now.clone()); // AP-SET-07: errors are swallowed
        }
    }

    /// Writes a change still waiting for its second (the window closing).
    pub fn flush(&self) {
        if let Some(store) = &self.store {
            let _blocked_or_failed = store.flush();
        }
    }
}

// ── Mappings ─────────────────────────────────────────────────────────────────────────────────────────────────────

/// The theme `ui.json` names: `System` (or anything unknown, AP-SET-08) follows Windows.
pub fn theme_for(name: &str, system_dark: bool) -> ThemeId {
    match name {
        "Graphite" => ThemeId::Graphite,
        "Slate" => ThemeId::Slate,
        "Midnight" => ThemeId::Midnight,
        "Treyarch" => ThemeId::Treyarch,
        "TreyarchLight" => ThemeId::TreyarchLight,
        "Light" => ThemeId::Light,
        _ if system_dark => ThemeId::Graphite,
        _ => ThemeId::Light,
    }
}

/// What a theme command writes to `Theme`.
pub fn theme_name(command: Command) -> Option<&'static str> {
    Some(match command {
        Command::ThemeSystem => "System",
        Command::ThemeGraphite => "Graphite",
        Command::ThemeSlate => "Slate",
        Command::ThemeMidnight => "Midnight",
        Command::ThemeTreyarch => "Treyarch",
        Command::ThemeTreyarchLight => "TreyarchLight",
        Command::ThemeLight => "Light",
        _ => return None,
    })
}

/// The Explorer's grouping `ui.json` names: `Type`, else (a bad or missing value too, AP-SET-08) `Gdt`.
pub fn grouping_for(name: &str) -> Grouping {
    if name == "Type" { Grouping::Type } else { Grouping::Gdt }
}

/// What `ui.json` calls a grouping.
pub fn grouping_name(grouping: Grouping) -> &'static str {
    match grouping {
        Grouping::Gdt => "Gdt",
        Grouping::Type => "Type",
    }
}

/// The grouping the Explorer starts with (AP-SET-08).
pub fn saved_grouping(cx: &App) -> Grouping {
    grouping_for(&snapshot(cx).grouping)
}

/// The Explorer's grouping changed: kept for the next start (a no-op while it is what is saved).
pub fn keep_grouping(grouping: Grouping, cx: &mut App) {
    if let Some(s) = get(cx) {
        s.update(cx, |s, _| s.update(|u| u.grouping = grouping_name(grouping).to_owned()));
    }
}

/// The Explorer's View options as saved (issue #1).
pub fn saved_view(cx: &App) -> crate::explorer::View {
    let s = snapshot(cx);
    crate::explorer::View { by_name: s.explorer_sort != "File", type_folders: s.explorer_type_folders, gdt_names: s.explorer_gdt_names }
}

/// Where the main window reopens (AP-WIN-12), as Titanium restores it.
pub fn placement(s: &UiSettings) -> Option<WindowPlacement> {
    s.main_window.as_ref().map(|p| WindowPlacement {
        width: p.width,
        height: p.height,
        x: f64::from(p.x),
        y: f64::from(p.y),
        maximized: p.maximized,
    })
}

#[allow(clippy::cast_possible_truncation, reason = "window coordinates are well inside i32")]
pub fn saved_placement(p: WindowPlacement) -> SavedPlacement {
    SavedPlacement { x: p.x.round() as i32, y: p.y.round() as i32, width: p.width, height: p.height, maximized: p.maximized }
}

/// An asset was renamed: pins and recents follow it (0.4.4 left them on the old name).
pub fn follow_rename(s: &mut UiSettings, from: &str, to: &str) {
    for name in &mut s.pinned {
        if eq_ignore_case(name, from) {
            *name = to.to_owned();
        }
    }
    for r in &mut s.recent {
        if eq_ignore_case(&r.name, from) {
            r.name = to.to_owned();
        }
    }
}

/// The Explorer's recents and pins as `ui.json` had them.
pub fn seed_nav(nav: &mut crate::nav::Nav, s: &UiSettings) {
    nav.recent = s.recent.iter().map(|r| r.name.clone()).collect();
    nav.pinned.clone_from(&s.pinned);
    nav.pinned_gdts.clone_from(&s.pinned_gdts);
}

/// Keeps the Explorer's recents and pins in `ui.json`: a name already there keeps when it was opened, a new one is
/// stamped `now` (AP-SET-13).
pub fn keep_nav(s: &mut UiSettings, nav: &crate::nav::Nav, now: std::time::SystemTime) {
    let names: Vec<&str> = s.recent.iter().map(|r| r.name.as_str()).collect();
    if names != nav.recent.iter().map(String::as_str).collect::<Vec<_>>() {
        let stamped = Timestamp::from_system_time(now);
        s.recent = nav
            .recent
            .iter()
            .map(|name| {
                let at = s.recent.iter().find(|r| r.name == *name).map_or_else(|| stamped.clone(), |r| r.opened_utc.clone());
                ap_files::settings::RecentEntry { name: name.clone(), opened_utc: at }
            })
            .collect();
    }
    s.pinned.clone_from(&nav.pinned);
    s.pinned_gdts.clone_from(&nav.pinned_gdts);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ap_files::settings::RecentEntry;

    #[test]
    fn ap_set_08_grouping_round_trips_and_a_bad_value_is_gdt() {
        assert_eq!(grouping_for("Type"), Grouping::Type);
        for bad in ["", "gdt", "type", "Folder", "1", "Gdt"] {
            assert_eq!(grouping_for(bad), Grouping::Gdt, "{bad:?}");
        }
        for g in [Grouping::Gdt, Grouping::Type] {
            assert_eq!(grouping_for(grouping_name(g)), g);
        }
        // Through the file: what is written reads back, and a hand-edited value falls back.
        let s = UiSettings { grouping: grouping_name(Grouping::Type).to_owned(), ..UiSettings::default() };
        let json = serde_json::to_string(&s).unwrap();
        let back: UiSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(grouping_for(&back.grouping), Grouping::Type);
        let hand: UiSettings = serde_json::from_str(r#"{"Grouping":"Sideways"}"#).unwrap();
        assert_eq!(grouping_for(&hand.grouping), Grouping::Gdt);
    }

    #[test]
    fn ap_set_08_unknown_theme_follows_windows() {
        assert_eq!(theme_for("Slate", true), ThemeId::Slate);
        assert_eq!(theme_for("Treyarch", false), ThemeId::Treyarch);
        assert_eq!(theme_for("TreyarchLight", true), ThemeId::TreyarchLight);
        assert_eq!(theme_name(Command::ThemeTreyarchLight), Some("TreyarchLight"));
        assert_eq!(theme_for("System", false), ThemeId::Light);
        assert_eq!(theme_for("Fancy", true), ThemeId::Graphite);
        assert_eq!(theme_name(Command::ThemeSystem), Some("System"));
    }

    #[test]
    fn ap_set_fix_pins_and_recents_follow_a_rename() {
        let mut s = UiSettings { pinned: vec!["Old".into(), "other".into()], ..UiSettings::default() };
        s.recent.push(RecentEntry { name: "old".into(), opened_utc: Timestamp::from_text("2026-01-01T00:00:00Z") });
        follow_rename(&mut s, "OLD", "new");
        assert_eq!(s.pinned, vec!["new".to_owned(), "other".to_owned()]);
        assert_eq!(s.recent[0].name, "new");
    }

    #[test]
    fn ap_set_13_recents_keep_their_times_and_new_ones_are_stamped() {
        let mut s = UiSettings::default();
        s.recent.push(RecentEntry { name: "b".into(), opened_utc: Timestamp::from_text("2026-01-01T00:00:00Z") });
        let nav = crate::nav::Nav { recent: vec!["a".into(), "b".into()], pinned: vec!["p".into()], ..Default::default() };
        keep_nav(&mut s, &nav, std::time::SystemTime::UNIX_EPOCH);
        assert_eq!(s.recent.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(s.recent[1].opened_utc.as_str(), "2026-01-01T00:00:00Z");
        assert_eq!(s.pinned, vec!["p".to_owned()]);
        let mut back = crate::nav::Nav::default();
        seed_nav(&mut back, &s);
        assert_eq!(back.recent, nav.recent);
    }

    #[test]
    fn ap_win_12_placement_round_trips() {
        let p = WindowPlacement { width: 1400., height: 900., x: -1500., y: 120., maximized: true };
        let saved = saved_placement(p);
        let s = UiSettings { main_window: Some(saved), ..UiSettings::default() };
        assert_eq!(placement(&s), Some(p));
        assert_eq!(placement(&UiSettings::default()), None);
    }

    #[test]
    fn ap_set_10_closing_a_small_window_keeps_the_saved_widths() {
        use crate::chrome::layout;
        let mut saved = ap_files::settings::UiSettings { explorer_width: 600.0, right_column_width: 400.0, ..Default::default() };
        // A small window fits both narrower, but the fit is only drawn: the settings are untouched.
        let inputs = layout::Inputs {
            window: 1100.0,
            left_saved: saved.explorer_width,
            right_shown: true,
            right_saved: saved.right_column_width,
            preview_layout: false,
        };
        let fitted = layout::fit(&inputs);
        assert!(fitted.right < 400.0 || fitted.sidebar < 600.0, "the window really is too small");
        // Closing records the window's placement and nothing else.
        let before = saved.clone();
        saved.main_window = Some(saved_placement(WindowPlacement { width: 1100.0, height: 640.0, x: 0.0, y: 0.0, maximized: false }));
        assert_eq!((saved.explorer_width, saved.right_column_width), (before.explorer_width, before.right_column_width));
    }

    #[test]
    fn ap_set_11_a_first_run_has_no_placement() {
        let fresh = ap_files::settings::UiSettings::default();
        assert!(placement(&fresh).is_none(), "no ui.json: the 1600 x 1000 first-run size applies");
        assert_eq!(crate::chrome::layout::FIRST_RUN, (1600.0, 1000.0));
        assert_eq!(crate::chrome::layout::MIN_WINDOW, (1100.0, 640.0));
    }
}
