//! The rules of "does this command apply now" that can be stated without a window (AP-CMD-04, AP-CMD-05, AP-CMD-15,
//! AP-CMD-28); `reason` in the parent module feeds them what the window knows.

use crate::commands::Command;

/// Restore previous version: the active asset's GDT is a file Apex read, and no save is running. Whether it has a
/// backup is looked for when the command runs, as the C# does: a menu is built every frame and must not list a folder.
pub fn restore_previous(has_path: bool, has_stamp: bool, saving: bool) -> Option<&'static str> {
    if !has_path || !has_stamp {
        Some("This GDT is not a file Apex read")
    } else if saving {
        Some("A save is running")
    } else {
        None
    }
}

/// Discard all changes: the session has changes, or entries of the last session found nothing to apply to.
pub fn discard_all(session_changes: usize, unapplied: bool) -> Option<&'static str> {
    (session_changes == 0 && !unapplied).then_some("Nothing has changed this session")
}

/// What a window key does with its command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// The command applies: it runs and the key is used.
    Run,
    /// It does not apply: the key goes on to whatever has the keyboard.
    PassThrough,
    /// It does not apply, but the key is used anyway: Ctrl+Tab never moves focus instead.
    Swallow,
}

/// What `command`'s key does when the command is (not) `available`.
pub fn key_action(command: Command, available: bool) -> KeyAction {
    if available {
        KeyAction::Run
    } else if matches!(command, Command::NextTab | Command::PreviousTab) {
        KeyAction::Swallow
    } else {
        KeyAction::PassThrough
    }
}

/// Commands whose keys work whatever the install: they open the menus or leave, not edit assets.
pub fn always_runs(command: Command) -> bool {
    matches!(
        command,
        Command::OpenFileMenu
            | Command::OpenEditMenu
            | Command::OpenViewMenu
            | Command::OpenAssetMenu
            | Command::OpenToolsMenu
            | Command::OpenHelpMenu
            | Command::Exit
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_cmd_04_an_unavailable_command_lets_its_key_through_except_ctrl_tab() {
        assert_eq!(key_action(Command::Rename, true), KeyAction::Run);
        assert_eq!(key_action(Command::Rename, false), KeyAction::PassThrough);
        assert_eq!(key_action(Command::GoToReference, false), KeyAction::PassThrough);
        assert_eq!(key_action(Command::PlayPause, false), KeyAction::PassThrough);
        // Ctrl+Tab and Ctrl+Shift+Tab are always used.
        assert_eq!(key_action(Command::NextTab, false), KeyAction::Swallow);
        assert_eq!(key_action(Command::PreviousTab, false), KeyAction::Swallow);
        assert_eq!(key_action(Command::NextTab, true), KeyAction::Run);
    }

    #[test]
    fn ap_cmd_04_the_menu_keys_and_exit_work_without_an_install() {
        for c in [Command::OpenFileMenu, Command::OpenHelpMenu, Command::Exit] {
            assert!(always_runs(c));
        }
        assert!(!always_runs(Command::SaveAll));
        assert!(!always_runs(Command::QuickOpen));
    }

    #[test]
    fn ap_cmd_15_restore_previous_needs_a_gdt_file_apex_read_and_no_save_running() {
        assert_eq!(restore_previous(true, true, false), None);
        assert!(restore_previous(false, true, false).is_some(), "sample data or a GDT made this session");
        assert!(restore_previous(true, false, false).is_some(), "a file Apex could not stamp");
        assert_eq!(restore_previous(true, true, true), Some("A save is running"));
    }

    #[test]
    fn ap_cmd_28_discard_all_needs_session_changes_or_entries_that_found_nothing() {
        assert!(discard_all(0, false).is_some());
        assert_eq!(discard_all(3, false), None);
        assert_eq!(discard_all(0, true), None);
    }
}
