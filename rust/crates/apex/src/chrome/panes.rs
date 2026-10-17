//! Pane focus order (AP-WIN-17, AP-CMD-38, AP-EDT-46). The widths and heights are `layout.rs`'s.

/// A pane F6 moves between, in 0.4.4's order: Explorer, the tabs and editor, Preview, Inspector, and an xanim's
/// properties panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Explorer,
    Editor,
    Preview,
    Inspector,
    Properties,
}

/// The pane F6 (`forward`) or Shift+F6 goes to from `current` (none focused yet starts at the first or last), among
/// the panes that are showing; wraps around.
pub fn next_pane(current: Option<Pane>, forward: bool, showing: &[Pane]) -> Option<Pane> {
    if showing.is_empty() {
        return None;
    }
    let at = current.and_then(|c| showing.iter().position(|p| *p == c));
    let to = match (at, forward) {
        (None, true) => 0,
        (None, false) => showing.len() - 1,
        (Some(i), true) => (i + 1) % showing.len(),
        (Some(i), false) => (i + showing.len() - 1) % showing.len(),
    };
    showing.get(to).copied()
}

/// The panes that are showing, in the order F6 walks them (AP-WIN-17): the Explorer when it is open, the editor when
/// an asset is, then what the right column holds.
pub fn showing(explorer: bool, editor: bool, right: super::layout::Right) -> Vec<Pane> {
    use super::layout::Right;
    let mut panes = Vec::new();
    if explorer {
        panes.push(Pane::Explorer);
    }
    if editor {
        panes.push(Pane::Editor);
    }
    match right {
        Right::Hidden => {}
        Right::Properties => panes.push(Pane::Properties),
        Right::PreviewOnly => panes.push(Pane::Preview),
        Right::InspectorOnly => panes.push(Pane::Inspector),
        Right::Both { .. } => {
            panes.push(Pane::Preview);
            panes.push(Pane::Inspector);
        }
    }
    panes
}

#[cfg(test)]
mod tests {
    use super::super::layout::Right;
    use super::*;

    #[test]
    fn ap_win_17_f6_walks_the_showing_panes_and_wraps() {
        let both = [Pane::Explorer, Pane::Editor];
        assert_eq!(next_pane(None, true, &both), Some(Pane::Explorer));
        assert_eq!(next_pane(None, false, &both), Some(Pane::Editor));
        assert_eq!(next_pane(Some(Pane::Explorer), true, &both), Some(Pane::Editor));
        assert_eq!(next_pane(Some(Pane::Editor), true, &both), Some(Pane::Explorer));
        assert_eq!(next_pane(Some(Pane::Explorer), false, &both), Some(Pane::Editor));
        // A hidden pane is skipped: only the editor shows.
        assert_eq!(next_pane(Some(Pane::Explorer), true, &[Pane::Editor]), Some(Pane::Editor));
        assert_eq!(next_pane(Some(Pane::Editor), true, &[]), None);
    }

    #[test]
    fn ap_cmd_38_f6_goes_through_preview_inspector_and_properties() {
        // An ordinary asset: Explorer, editor, Preview, Inspector, round again.
        let all = showing(true, true, Right::Both { folded: false });
        assert_eq!(all, [Pane::Explorer, Pane::Editor, Pane::Preview, Pane::Inspector]);
        assert_eq!(next_pane(Some(Pane::Editor), true, &all), Some(Pane::Preview));
        assert_eq!(next_pane(Some(Pane::Preview), true, &all), Some(Pane::Inspector));
        assert_eq!(next_pane(Some(Pane::Inspector), true, &all), Some(Pane::Explorer));
        assert_eq!(next_pane(Some(Pane::Explorer), false, &all), Some(Pane::Inspector));
        // An xanim shows its properties panel instead of both.
        assert_eq!(showing(true, true, Right::Properties), [Pane::Explorer, Pane::Editor, Pane::Properties]);
        // The Explorer folded, a recoil preview alone, nothing open.
        assert_eq!(showing(false, true, Right::PreviewOnly), [Pane::Editor, Pane::Preview]);
        assert_eq!(showing(true, false, Right::Hidden), [Pane::Explorer]);
        assert_eq!(showing(true, true, Right::InspectorOnly), [Pane::Explorer, Pane::Editor, Pane::Inspector]);
    }
}
