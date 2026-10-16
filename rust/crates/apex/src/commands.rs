//! Every command in Apex, defined once (C# `CommandCatalog`, AP-CMD): id, name, category, glyph, keys, scope and the
//! words the palette also matches. APE's own shortcuts (Ctrl+N, Ctrl+Shift+N, Ctrl+S, Ctrl+Z, Ctrl+Y, Ctrl+T, Ctrl+W,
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
    pub id: &'static str,
    pub name: &'static str,
    /// The palette's category ("Asset", "Go"…), shown as "Asset: Rename…".
    pub category: &'static str,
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
    ($( $variant:ident = $id:literal, $name:literal, $cat:literal, $glyph:literal, $scope:ident, [$($key:literal),*], $kw:literal, $toggle:literal, $on:expr; )*) => {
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
            id: $id,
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
    QuickOpen = "go.asset", "Go to asset…", "Go", "⌕", Window, ["ctrl-p"], "quick open search find", false, None;
    ShowCommands = "go.commands", "Show all commands", "Go", "›", Window, ["ctrl-shift-p"], "palette", false, None;
    OpenRecent = "go.recent", "Open recent…", "Go", "◷", Window, ["ctrl-e"], "", false, None;
    GoToProperty = "go.property", "Go to property…", "Go", "≡", Window, [], "field key", false, None;
    Back = "go.back", "Back", "Go", "‹", Window, ["alt-left"], "history previous", false, None;
    Forward = "go.forward", "Forward", "Go", "›", Window, ["alt-right"], "history next", false, None;
    // ── Asset (APE's File menu, plus what Apex adds per asset) ──
    NewAsset = "asset.new", "New asset…", "Asset", "+", Window, ["ctrl-n"], "create", false, None;
    NewGdt = "gdt.new", "New GDT…", "Asset", "+", Window, ["ctrl-shift-n"], "create file", false, None;
    SaveAll = "file.saveAll", "Save all", "Asset", "↓", Window, ["ctrl-s"], "write gdt files", false, None;
    RestorePrevious = "gdt.restorePrevious", "Restore previous version of this GDT", "Asset", "↶", Window, [], "backup revert undo save file", false, None;
    Compare = "asset.compare", "Compare", "Asset", "⇄", Window, ["ctrl-d"], "diff", false, None;
    Rename = "asset.rename", "Rename…", "Asset", "✎", Window, ["f2"], "", false, None;
    Duplicate = "asset.duplicate", "Duplicate", "Asset", "⎘", Window, [], "copy clone", false, None;
    DuplicateTo = "asset.duplicateTo", "Duplicate to…", "Asset", "⎘", Window, [], "copy clone another gdt", false, None;
    MoveTo = "asset.moveTo", "Move to…", "Asset", "→", Window, [], "another gdt file relocate", false, None;
    Derive = "asset.derive", "Derive", "Asset", "↳", Window, [], "inherit child parent template based on", false, None;
    Underive = "asset.underive", "Underive", "Asset", "⇤", Window, [], "flatten detach parent inherited values root", false, None;
    ChangeWeaponClass = "asset.changeWeaponClass", "Change weapon class…", "Asset", "⌖", Window, [], "remap convert type deffile gdf bulletweapon projectileweapon grenadeweapon meleeweapon dualwieldweapon", false, None;
    CopyAssets = "asset.copy", "Copy", "Asset", "⧉", Explorer, ["ctrl-c"], "clipboard assets paste", false, None;
    CutAssets = "asset.cut", "Cut", "Asset", "✂", Explorer, ["ctrl-x"], "clipboard move assets paste", false, None;
    PasteAssets = "asset.paste", "Paste", "Asset", "⎗", Explorer, ["ctrl-v"], "clipboard assets gdt", false, None;
    Delete = "asset.delete", "Delete", "Asset", "✕", Explorer, ["delete"], "remove", false, None;
    Pin = "asset.pin", "Pin to Explorer", "Asset", "⇱", Window, [], "unpin favorite", true, None;
    Reveal = "asset.reveal", "Reveal in Explorer", "Asset", "◎", Window, ["alt-f1"], "locate show tree", false, None;
    CopyName = "asset.copyName", "Copy name", "Asset", "⧉", Window, [], "clipboard", false, None;
    UseInMap = "asset.useInMap", "Use in map…", "Asset", "→", Window, [], "stock shipped game name dragon carry", false, None;
    CreateLocalCopy = "asset.createLocalCopy", "Create local copy…", "Asset", "⎘", Window, [], "stock shipped game clone extract copy into map", false, None;
    GoToParent = "asset.goToParent", "Open parent", "Asset", "↑", Window, [], "template derived based on", false, None;
    GoToReference = "asset.goToReference", "Go to reference", "Asset", "→", Window, ["f12"], "follow open referenced", false, None;
    UndoAllChanges = "asset.undoAll", "Undo all changes", "Asset", "↶", Window, [], "revert discard", false, None;
    DiscardAll = "session.discardAll", "Discard all changes", "Asset", "✕", Window, [], "session revert every change reset undo", false, None;
    // ── Edit ──
    Undo = "edit.undo", "Undo", "Edit", "↶", Window, ["ctrl-z"], "", false, None;
    Redo = "edit.redo", "Redo", "Edit", "↷", Window, ["ctrl-shift-z", "ctrl-y"], "", false, None;
    FilterProperties = "edit.filterProperties", "Filter properties", "Edit", "⌕", Window, ["ctrl-f"], "find search", false, None;
    // ── Editor views (APE's View menu: Normal / Specified / Non-Default) ──
    ShowAllProperties = "editor.viewAll", "Show all properties", "Editor", "≡", Window, [], "normal view", false, None;
    ShowSetProperties = "editor.viewSet", "Show set properties", "Editor", "◉", Window, [], "view specified values held", false, None;
    AddProperty = "editor.addProperty", "Add property", "Editor", "+", Window, [], "set key unset new show", false, None;
    ShowChangedProperties = "editor.viewChanged", "Show changed properties", "Editor", "●", Window, [], "view session edits", false, None;
    ShowProblemProperties = "editor.viewProblems", "Show properties with problems", "Editor", "⚠", Window, [], "view validation errors", false, None;
    ShowOverrides = "editor.viewOverrides", "Show overrides", "Editor", "◐", Window, [], "view specified parent differs", false, None;
    // ── Tabs ──
    NewTab = "tab.new", "New tab…", "Tab", "+", Window, ["ctrl-t"], "open", false, None;
    CloseTab = "tab.close", "Close tab", "Tab", "✕", Window, ["ctrl-w"], "", false, None;
    CloseOtherTabs = "tab.closeOthers", "Close other tabs", "Tab", "✕", Window, [], "", false, None;
    NextTab = "tab.next", "Next tab", "Tab", "→", Window, ["ctrl-tab"], "switch cycle recent", false, None;
    PreviousTab = "tab.previous", "Previous tab", "Tab", "←", Window, ["ctrl-shift-tab"], "switch cycle recent", false, None;
    ShowAllTabs = "tab.all", "Show all tabs", "Tab", "▾", Window, ["ctrl-shift-a"], "list overflow", false, None;
    // ── View ──
    ToggleExplorer = "view.explorer", "Show Explorer", "View", "◧", Window, ["ctrl-b"], "hide toggle sidebar", true, None;
    ToggleInspector = "view.inspector", "Show Inspector", "View", "◨", Window, ["ctrl-shift-b"], "hide toggle", true, None;
    MaximizePreview = "view.maximizePreview", "Maximize preview", "View", "⤢", Window, ["ctrl-shift-m"], "layout restore editing", true, Some("Restore preview");
    PreviewWindow = "view.previewWindow", "Preview in its own window", "View", "⧉", Window, ["ctrl-shift-o"], "float pop out dock", true, Some("Dock preview");
    NextPane = "view.nextPane", "Focus next pane", "View", "→", Window, ["f6"], "", false, None;
    PreviousPane = "view.previousPane", "Focus previous pane", "View", "←", Window, ["shift-f6"], "", false, None;
    ThemeSystem = "view.themeSystem", "Match Windows theme", "View", "◑", Window, [], "appearance dark light mode system colour color", true, None;
    ThemeGraphite = "view.themeGraphite", "Graphite theme", "View", "●", Window, [], "appearance dark mode grey gray colour color", true, None;
    ThemeSlate = "view.themeSlate", "Slate theme", "View", "●", Window, [], "appearance dark mode blue colour color", true, None;
    ThemeMidnight = "view.themeMidnight", "Midnight theme", "View", "●", Window, [], "appearance dark mode black high contrast colour color", true, None;
    ThemeLight = "view.themeLight", "Light theme", "View", "○", Window, [], "appearance light mode white day colour color", true, None;
    CheckForUpdates = "app.checkUpdates", "Check for updates", "View", "↓", Window, [], "update updates new version release latest github download install", false, None;
    SyncWithRadiant = "app.syncRadiant", "Sync changes with Radiant", "View", "⇄", Window, [], "radiant ape live notify gdtdb database changes log other applications", true, None;
    WhatsNew = "app.whatsNew", "What's new", "View", "✦", Window, [], "release notes changelog changes latest version updated", false, None;
    Components = "app.components", "Components", "View", "▦", Window, [], "stock library dragon blackbird radiant plugin ultrasound installed versions use directly", false, None;
    StockSounds = "app.stockSounds", "Stock sounds", "View", "♪", Window, [], "sound aliases audio banks listen play preview game shipped stock library soundalias copy", false, None;
    About = "app.about", "About Apex", "View", "ⓘ", Window, [], "version info information release", false, None;
    Exit = "app.exit", "Exit", "View", "✕", Window, ["alt-f4"], "quit close", false, None;
    // ── Explorer ──
    SearchAssets = "explorer.search", "Search assets", "Explorer", "⌕", Window, ["ctrl-shift-f"], "filter find", false, None;
    GroupByGdt = "explorer.groupByGdt", "Group by GDT file", "Explorer", "▣", Window, ["alt-1"], "", true, None;
    GroupByType = "explorer.groupByType", "Group by type", "Explorer", "▣", Window, ["alt-2"], "", true, None;
    ShowChangedAssets = "explorer.showChanged", "Show changed assets", "Explorer", "●", Window, [], "review session edits", false, None;
    ShowProblemAssets = "explorer.showProblems", "Show assets with problems", "Explorer", "⚠", Window, [], "validation errors", true, None;
    ClearFilters = "explorer.clearFilters", "Clear all filters", "Explorer", "✕", Window, [], "reset search", false, None;
    CollapseAll = "explorer.collapseAll", "Collapse all", "Explorer", "⊟", Explorer, ["ctrl-left"], "fold close groups tree", false, None;
    OpenAsTable = "explorer.openTable", "Open results as table", "Explorer", "⊞", Window, [], "spreadsheet bulk edit", false, None;
    // ── Preview ──
    PlayPause = "preview.playPause", "Play/pause", "Preview", "▶", AnimPreview, ["space"], "", false, None;
    PreviousFrame = "preview.previousFrame", "Previous frame", "Preview", "◀", AnimPreview, ["left", ","], "", false, None;
    NextFrame = "preview.nextFrame", "Next frame", "Preview", "▶", AnimPreview, ["right", "."], "", false, None;
    FirstFrame = "preview.firstFrame", "First frame", "Preview", "⏮", AnimPreview, ["home"], "", false, None;
    LastFrame = "preview.lastFrame", "Last frame", "Preview", "⏭", AnimPreview, ["end"], "", false, None;
    FramePreview = "preview.frame", "Frame", "Preview", "⛶", Viewport, ["home", "f"], "fit zoom reset camera", false, None;
    Fire = "preview.fire", "Fire", "Preview", "•", RecoilPreview, ["space"], "shoot recoil kick trigger", false, None;
    AimDownSights = "preview.aimDownSights", "Aim down sights", "Preview", "◎", RecoilPreview, ["a"], "ads hip recoil", true, None;
    ResetRecoil = "preview.resetRecoil", "Reset recoil", "Preview", "↺", RecoilPreview, ["r"], "kick burst rest", false, None;
    // ── Menu bar access (new in the port: AP-WIN-02) ──
    OpenFileMenu = "menu.file", "Open the File menu", "View", "", Window, ["f10", "alt-f"], "", false, None;
    OpenEditMenu = "menu.edit", "Open the Edit menu", "View", "", Window, ["alt-e"], "", false, None;
    OpenViewMenu = "menu.view", "Open the View menu", "View", "", Window, ["alt-v"], "", false, None;
    OpenAssetMenu = "menu.asset", "Open the Asset menu", "View", "", Window, ["alt-a"], "", false, None;
    OpenToolsMenu = "menu.tools", "Open the Tools menu", "View", "", Window, ["alt-t"], "", false, None;
    OpenHelpMenu = "menu.help", "Open the Help menu", "View", "", Window, ["alt-h"], "", false, None;
}

impl Command {
    pub fn info(self) -> &'static Info {
        // Every variant has exactly one entry, generated from the same table.
        ALL.iter().find(|i| i.command == self).unwrap_or(&ALL[0])
    }
}

/// What the palette shows when nothing is typed: Quick Open's sentence (AP-PAL).
pub const PALETTE_SENTENCE: &str = "Go to asset, or type > for commands, @ for a property";
/// The title bar's box is too narrow for the sentence; the sentence is its tooltip.
pub const PALETTE_BOX_TEXT: &str = "Go to asset or command";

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
    #[cfg(test)]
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
    let info = command.info();
    MenuEntry::item(info.name, move |window, cx| run(command, window, cx)).keys(Some(command.action()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_cmd_01_ids_are_unique_and_keys_are_unique_per_scope() {
        let mut ids: Vec<_> = ALL.iter().map(|i| i.id).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len(), "duplicate command ids");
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
    fn no_window_key_is_a_bare_letter() {
        // Bare keys in the window scope would fire while typing in a field (AP-CMD-03).
        for info in ALL.iter().filter(|i| i.scope == Scope::Window) {
            for key in info.keys {
                assert!(key.contains('-') || key.starts_with('f'), "{} has bare key {key}", info.id);
            }
        }
    }
}
