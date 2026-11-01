//! What the asset commands do and ask (AP-BRW, AP-EDT): New asset and New GDT, Rename, Duplicate, Duplicate to…,
//! Move to…, Derive, Underive, Change weapon class…, Delete, Cut/Copy/Paste, Pin, Copy name, Reveal in Explorer. Each
//! goes through the store's own operations, so undo, the journal and the Explorer follow; a command's dialog or
//! palette is here, its rules are `ap_model`'s.
//!
//! A command acts on assets chosen by where it came from: the Explorer's selection when the Explorer has the keyboard
//! (or the command is Explorer-scoped, or came from its menu), else the asset open in the editor.

mod avail;
mod class;
mod new;
mod place;
mod refs;
mod rename;
mod revert;
pub(crate) mod settings;

use ap_model::record::{GdtId, RecordId};
use ap_model::store::{AssetStore, StoreEvent, UNKNOWN_TYPE};
use titanium::prelude::*;

use crate::commands::{Command, Scope};
use crate::document::Document;
use crate::palette::{self, Kind};
use crate::workbench::Workbench;

pub use avail::{KeyAction, always_runs, key_action};
pub use refs::ReferenceCheck;

/// Apex's dialogs are 0.4.4's cards: 430 wide, and a confirm opens with Cancel focused (AP-SHELL-33). Called once at start.
pub fn apply_dialog_defaults() {
    titanium::dialog::set_default_width(Width::Dialog430);
    titanium::dialog::set_confirm_focuses_cancel(true);
}

/// What the asset commands keep between steps: deletes waiting on their reference scan.
#[derive(Default)]
pub struct Ops {
    pub(crate) deletes: std::collections::HashMap<RecordId, ReferenceCheck>,
}

/// A dialog's `on_close`: the window's keys come back to the workbench, as they were before it opened.
pub(crate) fn refocus(bench: &Entity<Workbench>) -> impl Fn(&mut Window, &mut App) + 'static {
    let bench = bench.clone();
    move |window, cx| {
        let bench = bench.clone();
        window.defer(cx, move |window, cx| bench.update(cx, |b, cx| b.refocus(window, cx)));
    }
}

/// Where a command from the Explorer's menu acts: these assets, or this GDT's row.
pub struct Aim {
    pub ids: Vec<RecordId>,
    pub gdt: Option<GdtId>,
}

/// Why `command` can't run now, as a menu says it; `None` when it can (AP-CMD-05). With no install nothing can.
pub fn reason(bench: &Workbench, command: Command, cx: &App) -> Option<&'static str> {
    let Some(doc) = bench.document.as_ref().map(|d| d.read(cx)) else { return Some("Needs a Black Ops III install") };
    let store = &doc.store;
    let active = bench.tabs.active_id();
    let explorer_has = !bench.explorer.read(cx).selected_assets(cx).is_empty();
    let asset = |ok: bool| if ok { None } else { Some("Open an asset first") };
    let rec = active.map(|id| store.record(id));
    // ── Stock (stock/): the stock library's commands, and what a shipped asset refuses ──
    if (matches!(command, Command::UseInMap | Command::CreateLocalCopy) || active.is_some_and(|id| bench.is_stock_id(id, cx)))
        && let Some(why) = crate::stock::run::reason(bench, command, cx)
    {
        return Some(why);
    }
    match command {
        // The Set view and Add property are for forms; an animation's properties live in its panel (AP-CMD-31).
        Command::AddProperty | Command::ShowSetProperties
            if bench.active_editor().is_some_and(|e| e.read(cx).is_anim_tab()) =>
        {
            Some("An animation's properties are in its panel")
        }
        Command::GoToProperty | Command::FilterProperties | Command::AddProperty | Command::ShowAllProperties => {
            asset(active.is_some())
        }
        Command::ShowSetProperties | Command::ShowChangedProperties | Command::ShowProblemProperties => {
            asset(active.is_some())
        }
        Command::ShowOverrides => match rec {
            None => Some("Open an asset first"),
            Some(r) if r.parent().is_none() => Some("Only a derived asset overrides anything"),
            Some(_) => None,
        },
        Command::Back => (!bench.tabs.can_go_back()).then_some("Nowhere to go back to"),
        Command::Forward => (!bench.tabs.can_go_forward()).then_some("Nowhere to go forward to"),
        Command::CloseTab => asset(active.is_some()),
        Command::CloseOtherTabs | Command::NextTab | Command::PreviousTab => {
            (bench.tabs.open.len() < 2).then_some("Needs a second tab")
        }
        Command::Rename
        | Command::Duplicate
        | Command::DuplicateTo
        | Command::MoveTo
        | Command::Derive
        | Command::Delete
        | Command::Pin
        | Command::Reveal
        | Command::CopyName
        | Command::CopyAssets
        | Command::CutAssets
        | Command::Compare => asset(active.is_some() || explorer_has),
        // Open results as table works over the Explorer's query, or every asset (AP-TBL-01).
        Command::OpenAsTable => None,
        Command::Underive => match rec {
            None => asset(explorer_has),
            Some(r) if r.parent().is_some_and(|p| store.find_typed(r.type_name(), p).is_some()) => None,
            Some(_) => Some("Not derived from an asset that is loaded"),
        },
        Command::GoToParent => match rec {
            Some(r) if r.parent().is_some_and(|p| store.find_typed(r.type_name(), p).is_some()) => None,
            _ => Some("No parent to open"),
        },
        Command::ChangeWeaponClass => match rec {
            None => asset(explorer_has),
            Some(r)
                if ap_model::store::is_weapon_type(r.type_name())
                    && !r.type_name().eq_ignore_ascii_case(UNKNOWN_TYPE) =>
            {
                None
            }
            Some(_) => Some("Only a weapon has a class"),
        },
        Command::PasteAssets => {
            let live = doc.nav.clip.as_ref().is_some_and(|c| c.ids.iter().any(|&i| store.record(i).is_live()));
            (!live).then_some("Nothing to paste: copy or cut assets first")
        }
        Command::RestorePrevious => match rec.map(|r| store.gdt(r.gdt())) {
            None => Some("Open an asset first"),
            Some(g) => avail::restore_previous(g.path().is_some(), g.stamp().is_some(), bench.persist.read(cx).is_save_running()),
        },
        Command::DiscardAll => avail::discard_all(store.session_change_count(), bench.persist.read(cx).has_unapplied()),
        Command::GoToReference => match bench.active_editor() {
            None => Some("Open an asset first"),
            Some(e) if e.read(cx).can_follow_reference(None, cx) => None,
            Some(_) => Some("Focus a reference that names a loaded asset"),
        },
        Command::ShowAllTabs => bench.tabs.open.is_empty().then_some("No tabs are open"),
        Command::PlayPause
        | Command::PreviousFrame
        | Command::NextFrame
        | Command::FirstFrame
        | Command::LastFrame
        | Command::FramePreview
        | Command::Fire
        | Command::AimDownSights
        | Command::ResetRecoil => crate::preview::reason(command, cx),
        Command::UndoAllChanges => match active {
            Some(id) if store.change_count(id) > 0 => None,
            Some(_) => Some("Nothing changed on this asset"),
            None => Some("Open an asset first"),
        },
        Command::CollapseAll => (!bench.explorer.read(cx).can_collapse_all()).then_some("Nothing is open"),
        Command::ClearFilters => (!bench.explorer.read(cx).has_filter()).then_some("Nothing is filtered"),
        _ => None,
    }
}

/// Whether `command` applies now.
pub fn available(bench: &Workbench, command: Command, cx: &App) -> bool {
    reason(bench, command, cx).is_none()
}

/// A toggle's state now, for the check in a menu and "On"/"Off" in the palette.
pub fn checked(bench: &Workbench, command: Command, cx: &App) -> Option<bool> {
    let doc = bench.document.as_ref().map(|d| d.read(cx));
    match command {
        Command::Pin => {
            let doc = doc?;
            let id = bench.tabs.active_id()?;
            Some(doc.nav.is_pinned(doc.store.record(id).name()))
        }
        Command::GroupByGdt => Some(bench.explorer.read(cx).grouping() == crate::explorer::Grouping::Gdt),
        Command::GroupByType => Some(bench.explorer.read(cx).grouping() == crate::explorer::Grouping::Type),
        Command::ToggleInspector => Some(bench.inspector),
        // The editor's views are toggles on the open tab's view (AP-CMD-31); Radiant sync is the saved setting (AP-CMD-41).
        Command::ShowAllProperties => bench.active_editor().map(|e| e.read(cx).view() == crate::editor::form::View::All),
        Command::ShowSetProperties => bench.active_editor().map(|e| e.read(cx).view() == crate::editor::form::View::Set),
        Command::ShowChangedProperties => bench.active_editor().map(|e| e.read(cx).view() == crate::editor::form::View::Changed),
        Command::ShowProblemProperties => bench.active_editor().map(|e| e.read(cx).view() == crate::editor::form::View::Problems),
        Command::ShowOverrides => bench.active_editor().map(|e| e.read(cx).view() == crate::editor::form::View::Overrides),
        Command::SyncWithRadiant => Some(bench.persist.read(cx).radiant_enabled(cx)),
        Command::ShowProblemAssets => {
            Some(bench.explorer.read(cx).has_chip("is:problems") && bench.chrome.explorer_visible)
        }
        // ── Chrome: the themes are a radio group on the saved choice, Match Windows among them; so is Show Explorer ──
        Command::ThemeSystem | Command::ThemeGraphite | Command::ThemeSlate | Command::ThemeMidnight | Command::ThemeLight => {
            crate::chrome::theme_checked(command, cx)
        }
        Command::ToggleExplorer => Some(bench.chrome.explorer_visible),
        // ── end Chrome ──
        _ => None,
    }
}

/// "gun", or "3 assets": what a status line calls the assets it acted on.
fn what(store: &AssetStore, ids: &[RecordId]) -> String {
    match ids {
        [one] => store.record(*one).name().to_owned(),
        _ => format!("{} assets", ap_model::query::group_thousands(ids.len())),
    }
}

impl Workbench {
    /// Runs a command that opens the palette or a dialog, or changes assets. `aim` says what a menu row meant;
    /// without it the command acts on the Explorer's selection or the open asset. Returns whether it was one.
    #[allow(clippy::too_many_lines, reason = "one arm per command")]
    pub(crate) fn run_asset_command(
        &mut self,
        command: Command,
        aim: Option<Aim>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let me = cx.entity();
        // Undo and redo are the open editor's; with none open they still take back a placement.
        if matches!(command, Command::Undo | Command::Redo) {
            if self.active_editor().is_some() || self.document.is_none() {
                return false;
            }
            self.history_without_editor(command == Command::Undo, window, cx);
            return true;
        }
        let handled = matches!(
            command,
            Command::QuickOpen
                | Command::ShowCommands
                | Command::OpenRecent
                | Command::GoToProperty
                | Command::NewTab
                | Command::NewAsset
                | Command::NewGdt
                | Command::Rename
                | Command::Duplicate
                | Command::DuplicateTo
                | Command::MoveTo
                | Command::Derive
                | Command::Underive
                | Command::ChangeWeaponClass
                | Command::Delete
                | Command::CopyAssets
                | Command::CutAssets
                | Command::PasteAssets
                | Command::Pin
                | Command::Reveal
                | Command::CopyName
                | Command::ShowInFileExplorer
                | Command::CopyGdtPath
                | Command::RevertToSaved
                | Command::RemoveOverrides
                | Command::ResetToDefaults
                | Command::GroupByGdt
                | Command::GroupByType
                | Command::CollapseAll
                | Command::Compare
                | Command::OpenAsTable
        );
        if !handled {
            return false;
        }
        if self.document.is_none() {
            return true;
        }
        // The Explorer's menu names its selection; a command from elsewhere means the query (table) or the tab.
        let from_menu = aim.is_some();
        let aim = aim.unwrap_or_else(|| self.aim_for(command, window, cx));
        // ── Stock (stock/): a shipped asset refuses edits ──
        if self.refuse_stock(command, &aim.ids, cx) {
            return true;
        }
        // Single-asset commands act on the row the keyboard is on (the last one picked).
        let one = aim.ids.last().copied();
        match command {
            Command::QuickOpen => palette::open(Kind::Assets, &me, window, cx),
            Command::NewTab => palette::open(Kind::NewTab, &me, window, cx),
            Command::OpenRecent => palette::open(Kind::Recent, &me, window, cx),
            Command::ShowCommands => palette::open(Kind::Commands, &me, window, cx),
            Command::GoToProperty => palette::open(Kind::Properties, &me, window, cx),
            Command::NewAsset => {
                let gdt = aim.gdt.or_else(|| self.explorer.read(cx).paste_target(cx));
                self.open_new_asset(gdt, window, cx);
            }
            Command::NewGdt => self.open_new_gdt(window, cx),
            Command::Rename => {
                if let Some(id) = one {
                    self.open_rename(id, window, cx);
                }
            }
            Command::Duplicate => {
                if let Some(id) = one {
                    self.duplicate_asset(id, window, cx);
                }
            }
            Command::DuplicateTo => self.pick_gdt_for(aim.ids, false, window, cx),
            Command::MoveTo => self.pick_gdt_for(aim.ids, true, window, cx),
            Command::Derive => {
                if let Some(id) = one {
                    self.derive_asset(id, window, cx);
                }
            }
            Command::Underive => {
                if let Some(id) = one {
                    self.underive_asset(id, window, cx);
                }
            }
            Command::ChangeWeaponClass => {
                if let Some(id) = one {
                    self.open_change_class(id, window, cx);
                }
            }
            Command::Delete => {
                if let Some(id) = one {
                    self.delete_asset(id, window, cx);
                }
            }
            Command::CopyAssets => self.clip_assets(aim.ids, false, cx),
            Command::CutAssets => self.clip_assets(aim.ids, true, cx),
            Command::PasteAssets => self.paste_assets(aim.gdt, window, cx),
            Command::Pin => match (aim.gdt, one) {
                (Some(g), _) => self.toggle_gdt_pin(g, cx),
                (None, Some(id)) => self.toggle_pin(id, cx),
                _ => {}
            },
            Command::Reveal => {
                if let Some(id) = one {
                    self.reveal_asset(id, window, cx);
                }
            }
            Command::CopyName => self.copy_names(&aim.ids, cx),
            // ── Issue #1: the file and revert commands, on the rows the menu was opened on ──
            Command::ShowInFileExplorer => self.show_in_file_explorer(&aim.ids, aim.gdt, window, cx),
            Command::CopyGdtPath => self.copy_gdt_paths(&aim.ids, aim.gdt, cx),
            Command::RevertToSaved => self.revert_to_saved(&aim.ids, window, cx),
            Command::RemoveOverrides => self.remove_overrides(&aim.ids, window, cx),
            Command::ResetToDefaults => self.reset_to_defaults(&aim.ids, window, cx),
            Command::GroupByGdt => self.explorer.update(cx, |e, cx| e.set_grouping(crate::explorer::Grouping::Gdt, cx)),
            Command::GroupByType => {
                self.explorer.update(cx, |e, cx| e.set_grouping(crate::explorer::Grouping::Type, cx))
            }
            Command::CollapseAll => self.explorer.update(cx, |e, cx| e.collapse_all(cx)),
            Command::Compare => {
                // The Explorer's selection compares when it holds two or more (AP-DOCK-02); one asset is the open tab
                // (AP-DOCK-01), as in the C#, where Ctrl+D always takes the tab.
                if from_menu || aim.ids.len() > 1 {
                    self.open_compare(&aim.ids, true, window, cx);
                } else {
                    let tab: Vec<RecordId> = self.tabs.active_id().into_iter().collect();
                    self.open_compare(&tab, false, window, cx);
                }
            }
            Command::OpenAsTable => {
                let selection = (from_menu && aim.ids.len() > 1).then(|| aim.ids.clone());
                self.open_table(selection, window, cx);
            }
            _ => {}
        }
        true
    }

    /// The assets a command acts on, by where it came from (see the module docs).
    fn aim_for(&self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> Aim {
        let from_explorer = command.info().scope == Scope::Explorer || tree_has_focus("explorer", window, cx);
        let explorer = self.explorer.read(cx);
        let selection = explorer.selected_assets(cx);
        let gdt = (command == Command::PasteAssets).then(|| explorer.paste_target(cx)).flatten();
        if from_explorer && !selection.is_empty() {
            return Aim { ids: selection, gdt };
        }
        Aim { ids: self.tabs.active_id().into_iter().collect(), gdt }
    }

    /// The document, changed through `f`; every view that follows it is told.
    pub(crate) fn edit<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut AssetStore) -> R) -> Option<R> {
        let doc = self.document.clone()?;
        Some(doc.update(cx, |d: &mut Document, cx| {
            let out = f(&mut d.store);
            cx.notify();
            out
        }))
    }

    /// After the store changed under a command (or an undo): tabs of assets that left close, names the store renamed
    /// are renamed in the recents and pins, and the Explorer redraws.
    pub(crate) fn follow_store(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else { return };
        let events = doc.update(cx, |d, _| d.store.take_events());
        // The assets the events name, so the Explorer rebuilds only their GDTs' rows (AP-BRW-15).
        let mut touched: Vec<RecordId> = Vec::new();
        for event in events {
            match event {
                StoreEvent::Removed { record } => {
                    self.tabs.forget(record);
                    touched.push(record);
                }
                StoreEvent::Renamed { record, from, to } => {
                    doc.update(cx, |d, _| d.nav.rename(&from, &to));
                    touched.push(record);
                }
                StoreEvent::Restored { record } => touched.push(record),
                StoreEvent::GdtRemoved { .. } => {}
            }
        }
        let gdts: Vec<GdtId> = touched.iter().map(|&r| doc.read(cx).store.record(r).gdt()).collect();
        // A tab whose asset is gone closes, however it went (a delete, an undo of a copy; AP-EDT-36).
        let gone: Vec<ap_model::record::RecordId> =
            self.tabs.open.iter().map(|t| t.id).filter(|&id| !doc.read(cx).store.record(id).is_live()).collect();
        for id in gone {
            self.tabs.forget(id);
        }
        self.forget_closed();
        self.explorer.update(cx, |e, cx| e.follow_store(&gdts, cx));
        cx.notify();
    }

    /// A message the user must acknowledge (a refusal): its title and the reason.
    pub(crate) fn alert(&self, title: &str, text: String, window: &mut Window, cx: &mut Context<Self>) {
        titanium::message::Message::new(title.to_owned(), text).open(window, cx, |_, _, _| {});
    }

    /// Ctrl+Z / Ctrl+Y with no asset open: the placement steps still undo (a delete, a paste).
    fn history_without_editor(&mut self, undo: bool, window: &mut Window, cx: &mut Context<Self>) {
        let now = crate::clock::now();
        let running = self.persist.read(cx).is_save_running();
        let Some(stepped) = self.edit(cx, |s| if undo { s.undo(None, running, now) } else { s.redo(None, running, now) })
        else {
            return;
        };
        use ap_model::placement::Stepped;
        let text = match stepped {
            Stepped::Placement { text, records } => {
                self.follow_store(cx);
                if let Some(&first) = records.first()
                    && self.document.as_ref().is_some_and(|d| d.read(cx).store.record(first).is_live())
                {
                    self.open_asset(first, true, window, cx);
                }
                Some(text)
            }
            Stepped::Dropped(text) => Some(text),
            Stepped::Blocked => Some(ap_model::placement::WAIT_FOR_SAVE.to_owned()),
            Stepped::Value(_) | Stepped::Nothing => None,
        };
        if let Some(text) = text {
            self.set_note(text.into(), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_shell_33_dialogs_open_430_wide() {
        apply_dialog_defaults();
        let spec = DialogSpec::message("t", titanium::prelude::text(Text::Body, "b"), "Close");
        assert_eq!(spec.width.px(), 430.);
        // A dialog that says its width keeps it.
        let wide = DialogSpec::message("t", titanium::prelude::text(Text::Body, "b"), "Close").width(Width::Dialog560);
        assert_eq!(wide.width.px(), 560.);
    }

    #[test]
    fn ap_shell_33_a_conflict_style_dialog_can_open_on_cancel() {
        let spec = DialogSpec::message("t", titanium::prelude::text(Text::Body, "b"), "Close").focus_cancel();
        assert!(spec.focus_cancel);
    }
}
