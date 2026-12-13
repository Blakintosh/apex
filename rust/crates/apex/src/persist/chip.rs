//! The top row's session chip (AP-SHELL-18): quiet until something needs attention. With no unsaved changes it isn't
//! there at all. With changes it is an amber dot and "<n> unsaved", which lists the changed assets when clicked, with
//! the Save button beside it as one split control. A save that just completed shows a calm "Saved" with a check for
//! [`SAVED_MILLIS`], then nothing; a change made meanwhile brings the unsaved chip back at once.

/// How long "Saved" stays after a save completes.
pub const SAVED_MILLIS: u64 = 1300;

/// The words of the confirmation, and its tooltip.
pub const SAVED_LABEL: &str = "Saved";
pub const SAVED_TIP: &str = "Every change is saved to the GDTs";

/// What the chip shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChipView {
    /// Nothing: no changes, no save just done.
    Hidden,
    /// The amber "<n> unsaved" chip (clicking lists the changed assets) and the Save button.
    Unsaved { label: String },
    /// "Saved", with a check, for [`SAVED_MILLIS`] after a save that completed.
    Saved,
}

/// The chip for `count` unsaved changes, `saved_recently` while a completed save's confirmation is showing. Changes
/// win over the confirmation: a change made during it is what needs attention.
pub fn chip(count: usize, saved_recently: bool) -> ChipView {
    if count > 0 {
        ChipView::Unsaved { label: format!("{} unsaved", ap_model::query::group_thousands(count)) }
    } else if saved_recently {
        ChipView::Saved
    } else {
        ChipView::Hidden
    }
}

/// Whether a save's result earns the "Saved" confirmation: it wrote what it planned with nothing refused. A save that
/// failed, half-saved (a banner says so) or stopped at the conflict dialog shows none.
pub fn save_confirmed(failed: bool, conflicts: bool) -> bool {
    !failed && !conflicts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_shell_18_no_changes_hides_the_chip() {
        assert_eq!(chip(0, false), ChipView::Hidden);
    }

    #[test]
    fn ap_shell_18_changes_make_an_amber_clickable_chip_and_a_save_button() {
        assert_eq!(chip(1, false), ChipView::Unsaved { label: "1 unsaved".to_owned() });
        assert_eq!(chip(1234, false), ChipView::Unsaved { label: "1,234 unsaved".to_owned() });
    }

    #[test]
    fn ap_shell_18_a_completed_save_shows_saved_for_a_moment() {
        assert_eq!(chip(0, true), ChipView::Saved);
        assert_eq!(SAVED_LABEL, "Saved");
        assert_eq!(SAVED_MILLIS, 1300);
        assert!(save_confirmed(false, false));
        // A save that failed or half-saved, or one waiting on the conflict dialog, shows no "Saved".
        assert!(!save_confirmed(true, false));
        assert!(!save_confirmed(false, true));
    }

    #[test]
    fn ap_shell_18_changes_beat_saved() {
        assert_eq!(chip(2, true), ChipView::Unsaved { label: "2 unsaved".to_owned() });
    }

    #[test]
    fn ap_shell_18_the_tooltip_says_ctrl_s_saves_and_whether_changes_are_kept() {
        let kept = super::super::flow::chip_tip(true);
        let held = super::super::flow::chip_tip(false);
        assert!(kept.contains("Ctrl+S") && kept.contains("across restarts"));
        assert!(held.contains("Ctrl+S") && held.contains("memory only"));
    }
}
