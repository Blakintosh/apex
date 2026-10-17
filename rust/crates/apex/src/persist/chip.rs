//! The title bar's session chip (AP-SHELL-18): a dot (amber with changes, faint without) and "No changes" / "<n>
//! unsaved"; it lists the changed assets when clicked, and is dead with none. The Save button shows only with changes.

/// What the chip shows for `count` unsaved changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChipView {
    pub label: String,
    /// The dot is amber (changes) rather than faint.
    pub amber: bool,
    /// Clicking lists the changed assets (`is:changed`).
    pub clickable: bool,
    /// The Save button beside it.
    pub save: bool,
}

pub fn chip(count: usize) -> ChipView {
    ChipView {
        label: if count == 0 { "No changes".to_owned() } else { format!("{} unsaved", ap_model::query::group_thousands(count)) },
        amber: count > 0,
        clickable: count > 0,
        save: count > 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_shell_18_no_changes_is_a_faint_dead_chip_without_save() {
        let v = chip(0);
        assert_eq!(v.label, "No changes");
        assert!(!v.amber && !v.clickable && !v.save);
    }

    #[test]
    fn ap_shell_18_changes_make_an_amber_clickable_chip_and_a_save_button() {
        let v = chip(1234);
        assert_eq!(v.label, "1,234 unsaved");
        assert!(v.amber && v.clickable && v.save);
    }

    #[test]
    fn ap_shell_18_the_tooltip_says_ctrl_s_saves_and_whether_changes_are_kept() {
        let kept = super::super::flow::chip_tip(true);
        let held = super::super::flow::chip_tip(false);
        assert!(kept.contains("Ctrl+S") && kept.contains("across restarts"));
        assert!(held.contains("Ctrl+S") && held.contains("memory only"));
    }
}
