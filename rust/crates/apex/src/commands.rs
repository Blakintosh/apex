//! Every command in Apex, defined once (C# `CommandCatalog`, AP-CMD): name, category, glyph, keys, scope and the words
//! the palette also matches. (The C# id is not carried: the enum is the id.) APE's own shortcuts (Ctrl+N, Ctrl+Shift+N, Ctrl+S, Ctrl+Z, Ctrl+Y, Ctrl+T, Ctrl+W,
//! read from asseteditor_modtools.exe's action table) stay on the same actions.
//!
//! One table drives everything: the `Command` enum, a GPUI action per command, the key bindings per scope, menu items
//! showing their keys, and the palette's rows.

use titanium::actions::{Action, KeyBinding, gpui};
use titanium::prelude::*;

/// Where a command's keys work. Window keys work anywhere in the window; the others only while that part has focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Window,
    Explorer,
    AnimPreview,
    Viewport,
    RecoilPreview,
}

impl Scope {
    /// The GPUI key context the part sets.
    pub fn context(self) -> &'static str {
        match self {
            Scope::Window => "Workbench",
            Scope::Explorer => "Explorer",
            Scope::AnimPreview => "AnimPreview",
            Scope::Viewport => "Viewport",
            Scope::RecoilPreview => "RecoilPreview",
        }
    }
}

/// A command's catalogue entry.
#[derive(Clone, Copy, Debug)]
pub struct Info {
    pub command: Command,
    pub name: &'static str,
    /// The palette's category ("Asset", "Go"…), shown as "Asset: Rename…".
    pub category: &'static str,
    /// The palette row's glyph (AP-PAL-05); empty for the menu-bar commands, which the palette doesn't list.
    pub glyph: &'static str,
    pub scope: Scope,
    /// GPUI keystrokes; the last one is the one menus show.
    pub keys: &'static [&'static str],
    pub keywords: &'static str,
    /// A checked/unchecked item in menus (Pin, Show Explorer, the themes).
    pub toggle: bool,
    /// A toggle's name while on ("Restore preview" for Maximize preview).
    pub on_name: Option<&'static str>,
}

macro_rules! catalog {
    ($( $variant:ident = $name:literal, $cat:literal, $glyph:literal, $scope:ident, [$($key:literal),*], $kw:literal, $toggle:literal, $on:expr; )*) => {
        /// Every command, in palette order: the ones used most come first when nothing is typed.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Command { $($variant,)* }

        /// One GPUI action per command, so keys and menus go through GPUI's own dispatch.
        pub mod act {
            use super::gpui;
            gpui::actions!(apex, [$($variant),*]);
        }

        /// The catalogue, in palette order.
        pub const ALL: &[Info] = &[$(Info {
            command: Command::$variant,
            name: $name,
            category: $cat,
            glyph: $glyph,
            scope: Scope::$scope,
            keys: &[$($key),*],
            keywords: $kw,
            toggle: $toggle,
            on_name: $on,
        },)*];

        impl Command {
            /// The GPUI action a menu item for this command dispatches, so the item shows its key.
            pub fn action(self) -> Box<dyn Action> {
                match self { $(Command::$variant => Box::new(act::$variant),)* }
            }
        }

        /// Every command's keys in its scope; a command with several keys shows its last in menus, so they're
        /// registered in reverse (GPUI shows the last binding registered).
        fn bindings() -> Vec<KeyBinding> {
            let mut out = Vec::new();
            $({
                let keys: &[&str] = &[$($key),*];
                for key in keys.iter().rev() {
                    out.push(KeyBinding::new(key, act::$variant, Some(Scope::$scope.context())));
                }
            })*
            out
        }

        /// Routes every command's action on `scope` to `run`.
        pub fn route(scope: KeyScope, run: impl Fn(Command, &mut Window, &mut App) + Clone + 'static) -> KeyScope {
            let mut scope = scope;
            $({
                let run = run.clone();
                scope = scope.on_action(move |_: &act::$variant, window, cx| run(Command::$variant, window, cx));
            })*
            scope
        }
    };
}

catalog! {
    // ── Go ──
    QuickOpen = "Go to asset…", "Go", "⌕", Window, ["ctrl-p"], "quick open search find", false, None;
    ShowCommands = "Show all commands", "Go", "›", Window, ["ctrl-shift-p"], "palette", false, None;
    OpenRecent = "Open recent…", "Go", "◷", Window, ["ctrl-e"], "", false, None;
    GoToProperty = "Go to property…", "Go", "≡", Window, [], "field key", false, None;
    Back = "Back", "Go", "‹", Window, ["alt-left"], "history previous", false, None;
    Forward = "Forward", "Go", "›", Window, ["alt-right"], "history next", false, None;
    // ── Asset (APE's File menu, plus what Apex adds per asset) ──
    NewAsset = "New asset…", "Asset", "+", Window, ["ctrl-n"], "create", false, None;
    NewGdt = "New GDT…", "Asset", "+", Window, ["ctrl-shift-n"], "create file", false, None;
    SaveAll = "Save all", "Asset", "↓", Window, ["ctrl-s"], "write gdt files", false, None;
    RestorePrevious = "Restore previous version of this GDT", "Asset", "↶", Window, [], "backup revert undo save file", false, None;
    Compare = "Compare", "Asset", "⇄", Window, ["ctrl-d"], "diff", false, None;
    Rename = "Rename…", "Asset", "✎", Window, ["f2"], "", false, None;
    Duplicate = "Duplicate", "Asset", "⎘", Window, [], "copy clone", false, None;
    DuplicateTo = "Duplicate to…", "Asset", "⎘", Window, [], "copy clone another gdt", false, None;
    MoveTo = "Move to…", "Asset", "→", Window, [], "another gdt file relocate", false, None;
    Derive = "Derive", "Asset", "↳", Window, [], "inherit child parent template based on", false, None;
    Underive = "Underive", "Asset", "⇤", Window, [], "flatten detach parent inherited values root", false, None;
    ChangeWeaponClass = "Change weapon class…", "Asset", "⌖", Window, [], "remap convert type deffile gdf bulletweapon projectileweapon grenadeweapon meleeweapon dualwieldweapon", false, None;
    CopyAssets = "Copy", "Asset", "⧉", Explorer, ["ctrl-c"], "clipboard assets paste", false, None;
    CutAssets = "Cut", "Asset", "✂", Explorer, ["ctrl-x"], "clipboard move assets paste", false, None;
    PasteAssets = "Paste", "Asset", "⎗", Explorer, ["ctrl-v"], "clipboard assets gdt", false, None;
    Delete = "Delete", "Asset", "✕", Explorer, ["delete"], "remove", false, None;
    Pin = "Pin to Explorer", "Asset", "⇱", Window, [], "unpin favorite", true, None;
    Reveal = "Reveal in Explorer", "Asset", "◎", Window, ["alt-f1"], "locate show tree", false, None;
    CopyName = "Copy name", "Asset", "⧉", Window, [], "clipboard", false, None;
    ShowInFileExplorer = "Show in File Explorer", "Asset", "▤", Window, [], "open containing folder gdt file windows explorer reveal", false, None;
    CopyGdtPath = "Copy GDT path", "Asset", "⧉", Window, [], "clipboard file folder location", false, None;
    RevertToSaved = "Revert to saved", "Asset", "↶", Window, [], "undo discard changes reset saved", false, None;
    RemoveOverrides = "Remove all overrides…", "Asset", "⇡", Window, [], "derived parent inherit clear own values revert", false, None;
    ResetToDefaults = "Reset to defaults…", "Asset", "↺", Window, [], "deffile default values clear reset", false, None;
    UseInMap = "Use in map…", "Asset", "→", Window, [], "stock shipped game name dragon carry", false, None;
    CreateLocalCopy = "Create local copy…", "Asset", "⎘", Window, [], "stock shipped game clone extract copy into map", false, None;
    GoToParent = "Open parent", "Asset", "↑", Window, [], "template derived based on", false, None;
    GoToReference = "Go to reference", "Asset", "→", Window, ["f12"], "follow open referenced", false, None;
    UndoAllChanges = "Undo all changes", "Asset", "↶", Window, [], "revert discard", false, None;
    DiscardAll = "Discard all changes", "Asset", "✕", Window, [], "session revert every change reset undo", false, None;
    // ── Edit ──
    Undo = "Undo", "Edit", "↶", Window, ["ctrl-z"], "", false, None;
    Redo = "Redo", "Edit", "↷", Window, ["ctrl-shift-z", "ctrl-y"], "", false, None;
    FilterProperties = "Filter properties", "Edit", "⌕", Window, ["ctrl-f"], "find search", false, None;
    // ── Editor views (APE's View menu: Normal / Specified / Non-Default) ──
    ShowAllProperties = "Show all properties", "Editor", "≡", Window, [], "normal view", true, None;
    ShowSetProperties = "Show set properties", "Editor", "◉", Window, [], "view specified values held", true, None;
    AddProperty = "Add property", "Editor", "+", Window, [], "set key unset new show", false, None;
    ShowChangedProperties = "Show changed properties", "Editor", "●", Window, [], "view session edits", true, None;
    ShowProblemProperties = "Show properties with problems", "Editor", "⚠", Window, [], "view validation errors", true, None;
    ShowOverrides = "Show overrides", "Editor", "◐", Window, [], "view specified parent differs", true, None;
    FindByValue = "Find assets with this value", "Editor", "⌕", Window, [], "search filter same property values explorer which assets set where", false, None;
    // ── Tabs ──
    NewTab = "New tab…", "Tab", "+", Window, ["ctrl-t"], "open", false, None;
    CloseTab = "Close tab", "Tab", "✕", Window, ["ctrl-w"], "", false, None;
    CloseOtherTabs = "Close other tabs", "Tab", "✕", Window, [], "", false, None;
    NextTab = "Next tab", "Tab", "→", Window, ["ctrl-tab"], "switch cycle recent", false, None;
    PreviousTab = "Previous tab", "Tab", "←", Window, ["ctrl-shift-tab"], "switch cycle recent", false, None;
    ShowAllTabs = "Show all tabs", "Tab", "▾", Window, ["ctrl-shift-a"], "list overflow", false, None;
    // ── View ──
    ToggleInspector = "Show xanim properties", "View", "◨", Window, ["ctrl-shift-b"], "hide toggle panel inspector", true, None;
    MaximizePreview = "Maximize preview", "View", "⤢", Window, ["ctrl-shift-m"], "layout restore editing", true, Some("Restore preview");
    ShowPreview = "Show preview", "View", "▣", Window, ["ctrl-alt-p"], "hide off turn 3d model render skim slow", true, None;
    PreviewWindow = "Preview in its own window", "View", "⧉", Window, ["ctrl-shift-o"], "float pop out dock", true, Some("Dock preview");
    NextPane = "Focus next pane", "View", "→", Window, ["f6"], "", false, None;
    PreviousPane = "Focus previous pane", "View", "←", Window, ["shift-f6"], "", false, None;
    TextBigger = "Bigger text", "View", "A+", Window, ["ctrl-="], "text size zoom larger font scale accessibility", false, None;
    TextSmaller = "Smaller text", "View", "A-", Window, ["ctrl--"], "text size zoom smaller font scale", false, None;
    TextDefault = "Default text size", "View", "A", Window, ["ctrl-0"], "text size zoom reset 100 font scale", false, None;
    ThemeSystem = "Match Windows theme", "View", "◑", Window, [], "appearance dark light mode system colour color", true, None;
    ThemeGraphite = "Graphite theme", "View", "●", Window, [], "appearance dark mode grey gray colour color", true, None;
    ThemeSlate = "Slate theme", "View", "●", Window, [], "appearance dark mode blue colour color", true, None;
    ThemeMidnight = "High contrast theme", "View", "◐", Window, [], "midnight appearance dark black high contrast low vision accessibility colour color", true, None;
    ThemeTreyarch = "Treyarch theme", "View", "●", Window, [], "appearance dark mode orange grey gray classic mod tools radiant colour color", true, None;
    ThemeTreyarchLight = "Treyarch Light theme", "View", "○", Window, [], "appearance light mode orange classic mod tools daylight colour color", true, None;
    ThemeLight = "Light theme", "View", "○", Window, [], "appearance light mode white day colour color", true, None;
    CheckForUpdates = "Check for updates", "View", "↓", Window, [], "update updates new version release latest github download install", false, None;
    SyncWithRadiant = "Sync changes with Radiant", "View", "⇄", Window, [], "radiant ape live notify gdtdb database changes log other applications", true, None;
    WhatsNew = "What's new", "View", "✦", Window, [], "release notes changelog changes latest version updated", false, None;
    Components = "Components", "View", "▦", Window, [], "stock library dragon blackbird radiant plugin ultrasound installed versions use directly", false, None;
    StockSounds = "Stock sounds", "View", "♪", Window, [], "sound aliases audio banks listen play preview game shipped stock library soundalias copy", false, None;
    Settings = "Settings…", "View", "⚙", Window, [], "preferences options preview default viewhands handmodel hands", false, None;
    About = "About Apex", "View", "ⓘ", Window, [], "version info information release", false, None;
    Exit = "Exit", "View", "✕", Window, ["alt-f4"], "quit close", false, None;
    // ── Explorer ──
    SearchAssets = "Search assets", "Explorer", "⌕", Window, ["ctrl-shift-f"], "filter find", false, None;
    GroupByGdt = "Group by GDT file", "Explorer", "▣", Window, ["alt-1"], "", true, None;
    GroupByType = "Group by type", "Explorer", "▣", Window, ["alt-2"], "", true, None;
    ShowChangedAssets = "Show changed assets", "Explorer", "●", Window, [], "review session edits", false, None;
    ShowProblemAssets = "Show assets with problems", "Explorer", "⚠", Window, [], "validation errors", true, None;
    ClearFilters = "Clear all filters", "Explorer", "✕", Window, [], "reset search", false, None;
    CollapseAll = "Collapse all", "Explorer", "⊟", Explorer, ["ctrl-left"], "fold close groups tree", false, None;
    // ── Preview ──
    PlayPause = "Play/pause", "Preview", "▶", AnimPreview, ["space"], "", false, None;
    PreviousFrame = "Previous frame", "Preview", "◀", AnimPreview, ["left", ","], "", false, None;
    NextFrame = "Next frame", "Preview", "▶", AnimPreview, ["right", "."], "", false, None;
    FirstFrame = "First frame", "Preview", "⏮", AnimPreview, ["home"], "", false, None;
    LastFrame = "Last frame", "Preview", "⏭", AnimPreview, ["end"], "", false, None;
    FramePreview = "Frame", "Preview", "⛶", Viewport, ["home", "f"], "fit zoom reset camera", false, None;
    CompareSaved = "Show saved version", "Preview", "⇄", Viewport, ["s"], "compare draft unsaved changes baseline before after material", true, Some("Show draft");
    Fire = "Fire", "Preview", "•", RecoilPreview, ["space"], "shoot recoil kick trigger", false, None;
    AimDownSights = "Aim down sights", "Preview", "◎", RecoilPreview, ["a"], "ads hip recoil", true, None;
    ResetRecoil = "Reset recoil", "Preview", "↺", RecoilPreview, ["r"], "kick burst rest", false, None;
    // ── Menu bar access (new in the port: AP-WIN-02) ──
    OpenFileMenu = "Open the File menu", "View", "", Window, ["f10", "alt-f"], "", false, None;
    OpenEditMenu = "Open the Edit menu", "View", "", Window, ["alt-e"], "", false, None;
    OpenViewMenu = "Open the View menu", "View", "", Window, ["alt-v"], "", false, None;
    OpenAssetMenu = "Open the Asset menu", "View", "", Window, ["alt-a"], "", false, None;
    OpenToolsMenu = "Open the Tools menu", "View", "", Window, ["alt-t"], "", false, None;
    OpenHelpMenu = "Open the Help menu", "View", "", Window, ["alt-h"], "", false, None;
}

impl Command {
    pub fn info(self) -> &'static Info {
        // Every variant has exactly one entry, generated from the same table.
        ALL.iter().find(|i| i.command == self).unwrap_or(&ALL[0])
    }
}

/// What the palette shows when nothing is typed: Quick Open's sentence (AP-PAL).
pub const PALETTE_SENTENCE: &str = "Go to asset, or type > for commands, @ for a property";

/// Binds every command's keys in its scope. A command listed with several keys shows its last in menus.
pub fn bind(cx: &mut App) {
    cx.bind_keys(bindings());
}

/// A GPUI keystroke as the user reads it (AP-CMD-02): "ctrl-shift-p" is "Ctrl+Shift+P", order Ctrl, Shift, Alt;
/// arrows are ←→↑↓, "escape" is "Esc", "enter" is "Enter"; a single letter is upper case.
pub fn key_text(keystroke: &str) -> String {
    let (mut ctrl, mut shift, mut alt) = (false, false, false);
    let mut key = "";
    for part in keystroke.split('-') {
        match part {
            "ctrl" | "control" | "secondary" | "cmd" => ctrl = true,
            "shift" => shift = true,
            "alt" => alt = true,
            "" => key = "-",
            other => key = other,
        }
    }
    let key = match key {
        "left" => "←".to_owned(),
        "right" => "→".to_owned(),
        "up" => "↑".to_owned(),
        "down" => "↓".to_owned(),
        "escape" => "Esc".to_owned(),
        "enter" => "Enter".to_owned(),
        k if k.chars().count() == 1 => k.to_uppercase(),
        k => {
            let mut c = k.chars();
            c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
        }
    };
    let mut out = String::new();
    for (on, name) in [(ctrl, "Ctrl"), (shift, "Shift"), (alt, "Alt")] {
        if on {
            out.push_str(name);
            out.push('+');
        }
    }
    out.push_str(&key);
    out
}

impl Command {
    /// The key a menu or the palette shows ("Ctrl+Shift+P"), or "" for a command with none.
    pub fn gesture_text(self) -> String {
        self.info().keys.last().map(|k| key_text(k)).unwrap_or_default()
    }

    /// "Rename… (F2)": the name, then every key (C# `TipFor`).
    pub fn tip(self) -> String {
        let info = self.info();
        if info.keys.is_empty() {
            return info.name.to_owned();
        }
        let keys: Vec<String> = info.keys.iter().map(|k| key_text(k)).collect();
        format!("{} ({})", info.name, keys.join(" or "))
    }
}

/// A menu item for `command`, showing its key, calling `run` when chosen.
pub fn item(command: Command, run: impl Fn(Command, &mut Window, &mut App) + 'static) -> MenuEntry {
    item_named(command, command.info().name, run)
}

/// [`item`] under another label: Back and Forward name where they go ("Back to ar_base", AP-EDT-07).
pub fn item_named(
    command: Command,
    label: impl Into<SharedString>,
    run: impl Fn(Command, &mut Window, &mut App) + 'static,
) -> MenuEntry {
    MenuEntry::item(label, move |window, cx| run(command, window, cx)).keys(Some(command.action()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_cmd_01_names_are_unique_and_keys_are_unique_per_scope() {
        let mut names: Vec<_> = ALL.iter().map(|i| (i.category, i.name)).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len(), "duplicate command names");
        for scope in [Scope::Window, Scope::Explorer, Scope::AnimPreview, Scope::Viewport, Scope::RecoilPreview] {
            let mut keys: Vec<_> = ALL.iter().filter(|i| i.scope == scope).flat_map(|i| i.keys.iter().copied()).collect();
            keys.sort_unstable();
            let n = keys.len();
            keys.dedup();
            assert_eq!(n, keys.len(), "a key is bound twice in {scope:?}");
        }
    }

    #[test]
    fn ap_cmd_ape_shortcuts_stay_on_apes_actions() {
        for (key, command) in [
            ("ctrl-n", Command::NewAsset),
            ("ctrl-shift-n", Command::NewGdt),
            ("ctrl-s", Command::SaveAll),
            ("ctrl-z", Command::Undo),
            ("ctrl-y", Command::Redo),
            ("ctrl-t", Command::NewTab),
            ("ctrl-w", Command::CloseTab),
        ] {
            assert!(command.info().keys.contains(&key), "{command:?} lost {key}");
        }
    }

    #[test]
    fn ap_cmd_02_key_text_reads_like_windows_writes_it() {
        assert_eq!(key_text("ctrl-shift-p"), "Ctrl+Shift+P");
        assert_eq!(key_text("alt-1"), "Alt+1");
        assert_eq!(key_text("alt-left"), "Alt+←");
        assert_eq!(key_text("f2"), "F2");
        assert_eq!(key_text("ctrl-tab"), "Ctrl+Tab");
        assert_eq!(key_text("escape"), "Esc");
        assert_eq!(Command::Redo.tip(), "Redo (Ctrl+Shift+Z or Ctrl+Y)");
        assert_eq!(Command::Redo.gesture_text(), "Ctrl+Y");
        assert_eq!(Command::Back.tip(), "Back (Alt+←)");
        assert_eq!(Command::About.tip(), "About Apex");
    }

    #[test]
    fn ap_edt_31_go_to_reference_and_reveal_have_their_keys() {
        assert!(Command::GoToReference.info().keys.contains(&"f12"));
        assert!(Command::Reveal.info().keys.contains(&"alt-f1"));
        assert_eq!(Command::GoToParent.info().name, "Open parent");
        assert_eq!(Command::CopyName.info().name, "Copy name");
    }

    #[test]
    fn no_window_key_is_a_bare_letter() {
        // Bare keys in the window scope would fire while typing in a field (AP-CMD-03).
        for info in ALL.iter().filter(|i| i.scope == Scope::Window) {
            for key in info.keys {
                assert!(key.contains('-') || key.starts_with('f'), "{} has bare key {key}", info.name);
            }
        }
    }

    /// A key with no chord and no function key: a text field that has focus takes it as typing.
    fn is_bare(key: &str) -> bool {
        let function_key = key.len() > 1 && key.starts_with('f') && key[1..].bytes().all(|b| b.is_ascii_digit());
        !key.contains('-') && !function_key
    }

    fn bare_keys(scope: Scope) -> Vec<&'static str> {
        ALL.iter().filter(|i| i.scope == scope).flat_map(|i| i.keys.iter().copied()).filter(|k| is_bare(k)).collect()
    }

    #[test]
    fn ap_cmd_03_bare_keys_live_only_where_no_text_field_takes_typing() {
        // Chase (ap-cmd-keys.chase) types Space, comma and Delete into the Explorer's search box: they stay text.
        assert!(bare_keys(Scope::Window).is_empty());
        assert_eq!(bare_keys(Scope::Explorer), vec!["delete"]);
        assert!(bare_keys(Scope::AnimPreview).contains(&"space"));
        assert!(bare_keys(Scope::RecoilPreview).contains(&"r"));
    }

    #[test]
    fn ap_cmd_09_ctrl_e_opens_the_recents_from_anywhere_in_the_window() {
        let info = Command::OpenRecent.info();
        assert_eq!(info.keys, ["ctrl-e"]);
        assert_eq!(info.scope, Scope::Window);
        assert_eq!(info.category, "Go");
    }

    #[test]
    fn ap_cmd_10_go_to_property_has_no_key_and_is_listed_under_go() {
        let info = Command::GoToProperty.info();
        assert!(info.keys.is_empty());
        assert_eq!(info.category, "Go");
        assert_eq!(info.name, "Go to property…");
    }

    #[test]
    fn ap_cmd_14_17_save_all_and_rename_are_window_keys() {
        // Ctrl+S saves every changed GDT (Chase: ap-cmd-keys.chase changes two GDTs); F2 renames the active asset, and
        // in the Explorer the selected row (the Explorer routes it to the selection).
        assert_eq!(Command::SaveAll.info().keys, ["ctrl-s"]);
        assert_eq!(Command::SaveAll.info().scope, Scope::Window);
        assert_eq!(Command::Rename.info().keys, ["f2"]);
        assert_eq!(Command::Rename.info().scope, Scope::Window);
    }

    #[test]
    fn ap_cmd_18_19_20_the_asset_copies_and_derivations_are_keyless_asset_commands() {
        for command in [Command::Duplicate, Command::DuplicateTo, Command::MoveTo, Command::Derive, Command::Underive] {
            let info = command.info();
            assert!(info.keys.is_empty(), "{} has a key", info.name);
            assert_eq!((info.category, info.scope), ("Asset", Scope::Window), "{}", info.name);
        }
        assert!(Command::ChangeWeaponClass.info().keywords.contains("bulletweapon"));
        assert!(Command::ChangeWeaponClass.info().keys.is_empty());
    }

    #[test]
    fn ap_cmd_21_22_copy_cut_paste_and_delete_are_explorer_keys() {
        assert_eq!(Command::CopyAssets.info().keys, ["ctrl-c"]);
        assert_eq!(Command::CutAssets.info().keys, ["ctrl-x"]);
        assert_eq!(Command::PasteAssets.info().keys, ["ctrl-v"]);
        assert_eq!(Command::Delete.info().keys, ["delete"]);
        for command in [Command::CopyAssets, Command::CutAssets, Command::PasteAssets, Command::Delete] {
            assert_eq!(command.info().scope, Scope::Explorer, "{:?}", command);
        }
    }

    #[test]
    fn ap_cmd_25_26_copy_name_and_open_parent_are_keyless_window_commands() {
        for command in [Command::CopyName, Command::GoToParent] {
            assert!(command.info().keys.is_empty());
            assert_eq!(command.info().scope, Scope::Window);
        }
        assert_eq!(Command::GoToParent.info().name, "Open parent");
    }

    #[test]
    fn ap_cmd_30_32_46_filter_new_tab_and_collapse_all_keys() {
        assert_eq!(Command::FilterProperties.info().keys, ["ctrl-f"]);
        assert_eq!(Command::NewTab.info().keys, ["ctrl-t"]);
        assert_eq!(Command::CollapseAll.info().keys, ["ctrl-left"]);
        assert_eq!(Command::CollapseAll.info().scope, Scope::Explorer);
    }

    #[test]
    fn ap_cmd_41_42_radiant_sync_is_a_toggle_and_the_four_view_commands_exist() {
        assert!(Command::SyncWithRadiant.info().toggle);
        assert_eq!(Command::SyncWithRadiant.info().category, "View");
        for command in [Command::WhatsNew, Command::Components, Command::StockSounds, Command::About] {
            let info = command.info();
            assert_eq!((info.category, info.scope), ("View", Scope::Window), "{}", info.name);
            assert!(!info.toggle);
        }
        assert_eq!(Command::About.info().name, "About Apex");
    }
}
