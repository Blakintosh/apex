//! The banners at the foot of the editor column (AP-SHELL-11, AP-SHELL-12) for what saving, the session and the
//! watcher have to say: newest on top, at most four (the oldest notice goes first, else the oldest error); an error
//! stays until dismissed, a notice goes after 8 s; the same text and kind again moves the banner to the top.

use titanium::prelude::*;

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
}

/// The banners, each with its action and a dismiss button. `on_action` gets the banner's id and action.
pub fn render(
    alerts: &Alerts,
    on_action: impl Fn(u64, Option<AlertAction>, &mut Window, &mut App) + Clone + 'static,
) -> Option<AnyElement> {
    if alerts.items.is_empty() {
        return None;
    }
    let banners = alerts.items.iter().map(|a| {
        let (intent, icon) = if a.error { (Intent::Danger, Icon::Warning) } else { (Intent::Accent, Icon::Info) };
        let id = a.id;
        let mut row = hstack().gap(Space::S2).justify(Justify::End);
        if let Some(action) = a.action {
            let run = on_action.clone();
            row = row.child(
                Button::new(("alert-action", id as usize), action.label())
                    .kind(ButtonKind::Secondary)
                    .size(ControlSize::Compact)
                    .on_click(move |_, window, cx| run(id, Some(action), window, cx)),
            );
        }
        let dismiss = on_action.clone();
        row = row.child(
            IconButton::new(("alert-dismiss", id as usize), Icon::Close, "Dismiss message")
                .kind(ButtonKind::Ghost)
                .size(ControlSize::Compact)
                .on_click(move |_, window, cx| dismiss(id, None, window, cx)),
        );
        let mut banner = Banner::new(("alert", id as usize), intent, icon, a.text.clone()).rows(vec![row.into_any_element()], true);
        if !a.detail.is_empty() {
            banner = banner.message(a.detail.clone());
        }
        banner.into_any_element()
    });
    Some(vstack().gap(Space::S2).pad(Space::S2).children(banners).into_any_element())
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
}
