//! The banners floating over the foot of the editor column (AP-SHELL-11, AP-SHELL-12) for what saving, the session and the
//! watcher have to say: newest on top, at most four (the oldest notice goes first, else the oldest error); an error
//! stays until dismissed, a notice goes after 8 s; the same text and kind again moves the banner to the top.

use titanium::prelude::*;
use titanium::shell::HoldRegion;

/// What a banner's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertAction {
    RetrySave,
    /// List the changed assets (the restore's "Review").
    Review,
    /// Show the crash log a recovered failure wrote (AP-BOOT-13).
    ShowLog,
    /// Open Windows' Region settings (AP-SHELL-40).
    OpenRegionSettings,
}

impl AlertAction {
    fn label(self) -> &'static str {
        match self {
            AlertAction::RetrySave => "Retry",
            AlertAction::Review => "Review",
            AlertAction::ShowLog => "Show log",
            AlertAction::OpenRegionSettings => "Open Region settings",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub id: u64,
    pub text: String,
    pub detail: String,
    pub error: bool,
    pub action: Option<AlertAction>,
}

/// How long a notice stays (AP-SHELL-11).
pub const NOTICE_SECONDS: u64 = 8;
const MAX: usize = 4;

#[derive(Default, Debug)]
pub struct Alerts {
    /// Newest first.
    pub items: Vec<Alert>,
    next: u64,
}

impl Alerts {
    /// Adds a banner; returns its id (a notice's timer dismisses it by id).
    pub fn push(&mut self, text: String, detail: String, error: bool, action: Option<AlertAction>) -> u64 {
        self.items.retain(|a| !(a.text == text && a.error == error));
        self.next += 1;
        let id = self.next;
        self.items.insert(0, Alert { id, text, detail, error, action });
        while self.items.len() > MAX {
            let drop = self.items.iter().rposition(|a| !a.error).unwrap_or(self.items.len() - 1);
            self.items.remove(drop);
        }
        id
    }

    pub fn dismiss(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|a| a.id != id);
        before != self.items.len()
    }

    /// Every banner offering `action` goes (a save that went through makes an earlier Retry moot). Returns how many.
    pub fn dismiss_action(&mut self, action: AlertAction) -> usize {
        let before = self.items.len();
        self.items.retain(|a| a.action != Some(action));
        before - self.items.len()
    }

    /// Whether the banner `id` is up.
    #[cfg(test)]
    pub fn has(&self, id: u64) -> bool {
        self.items.iter().any(|a| a.id == id)
    }

    /// The newest banner's id (Esc dismisses it, AP-DOCK-10).
    pub fn top(&self) -> Option<u64> {
        self.items.first().map(|a| a.id)
    }

    pub fn is_notice(&self, id: u64) -> bool {
        self.items.iter().any(|a| a.id == id && !a.error)
    }
}

/// What the dismiss button says on hover; its accessible name stays "Dismiss message" (AP-SHELL-12).
pub const DISMISS_TIP: &str = "Dismiss (Esc)";

/// The banners, newest first, each with its action and a dismiss button. `on_action` gets the banner's id and action;
/// `on_hold` gets the id and whether the pointer or keyboard is on the banner (a notice waits while it is read).
/// Detail is the tooltip, never the text.
pub fn render(
    alerts: &Alerts,
    on_action: impl Fn(u64, Option<AlertAction>, &mut Window, &mut App) + Clone + 'static,
    on_hold: impl Fn(u64, bool, &mut Window, &mut App) + Clone + 'static,
) -> Vec<AnyElement> {
    alerts
        .items
        .iter()
        .map(|a| {
            let (intent, icon) = if a.error { (Intent::Danger, Icon::Warning) } else { (Intent::Accent, Icon::Info) };
            let id = a.id;
            // The action and the dismiss button sit at the end of the text's line: a row of their own under it made a
            // one-line message two lines high, with the × alone in an empty band.
            let mut banner = Banner::new(("alert", id as usize), intent, icon, a.text.clone());
            if let Some(action) = a.action {
                let run = on_action.clone();
                banner = banner.trailing(
                    Button::new(("alert-action", id as usize), action.label())
                        .kind(ButtonKind::Secondary)
                        .size(ControlSize::Compact)
                        .on_click(move |_, window, cx| run(id, Some(action), window, cx)),
                );
            }
            let dismiss = on_action.clone();
            banner = banner.trailing(
                IconButton::new(("alert-dismiss", id as usize), Icon::Close, "Dismiss message")
                    .tooltip(DISMISS_TIP)
                    .kind(ButtonKind::Ghost)
                    .size(ControlSize::Compact)
                    .on_click(move |_, window, cx| dismiss(id, None, window, cx)),
            );
            if !a.detail.is_empty() {
                banner = banner.tooltip(a.detail.clone());
            }
            let hold = on_hold.clone();
            HoldRegion::new(("alert-hold", id as usize), banner).on_hold(move |held, window, cx| hold(id, held, window, cx)).into_any_element()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_shell_11_newest_first_same_text_moves_up_and_notices_go_first() {
        let mut a = Alerts::default();
        a.push("e1".into(), String::new(), true, None);
        a.push("n1".into(), String::new(), false, None);
        a.push("e2".into(), String::new(), true, None);
        a.push("e1".into(), String::new(), true, None);
        assert_eq!(a.items.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(), ["e1", "e2", "n1"]);
        a.push("e3".into(), String::new(), true, None);
        a.push("e4".into(), String::new(), true, None);
        // Five: the notice goes, every error stays.
        assert_eq!(a.items.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(), ["e4", "e3", "e1", "e2"]);
        a.push("e5".into(), String::new(), true, None);
        assert_eq!(a.items.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(), ["e5", "e4", "e3", "e1"]);
    }

    #[test]
    fn ap_shell_11_a_notice_is_told_from_an_error_and_esc_takes_the_newest() {
        let mut a = Alerts::default();
        let error = a.push("e".into(), String::new(), true, None);
        let notice = a.push("n".into(), "why".into(), false, None);
        assert!(a.is_notice(notice));
        assert!(!a.is_notice(error));
        assert_eq!(a.top(), Some(notice));
        assert!(a.dismiss(a.top().unwrap_or(0)));
        assert_eq!(a.top(), Some(error));
        assert!(a.dismiss(error));
        assert_eq!(a.top(), None);
    }

    #[test]
    fn ap_save_15_a_save_that_went_through_takes_down_every_retry_banner_and_nothing_else() {
        let mut a = Alerts::default();
        let first = a.push("Apex couldn't save.".into(), String::new(), true, Some(AlertAction::RetrySave));
        let other = a.push("a.gdt: Access is denied.".into(), String::new(), true, Some(AlertAction::RetrySave));
        let log = a.push("Something failed".into(), String::new(), true, Some(AlertAction::ShowLog));
        assert_eq!(a.dismiss_action(AlertAction::RetrySave), 2);
        assert!(!a.has(first) && !a.has(other));
        assert!(a.has(log));
        assert_eq!(a.dismiss_action(AlertAction::RetrySave), 0);
    }

    #[test]
    fn ap_shell_12_the_dismiss_button_says_esc_on_hover() {
        assert_eq!(DISMISS_TIP, "Dismiss (Esc)");
    }
}
