//! Pane focus order (AP-WIN-17, AP-CMD-38, AP-EDT-46). The widths and heights are `layout.rs`'s.

/// A pane F6 moves between, in the order the window lays them out: down the left column (Preview, the asset list, the
/// Filters), then the editor, then an xanim's properties panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Preview,
    Assets,
    Filters,
    Editor,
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

/// The panes that are showing, in the order F6 walks them (AP-WIN-17): the preview when it has something to hold the
/// keyboard, the asset list and the Filters unless the Preview layout tucks them away, the editor when an asset is
/// open, then what its right holds.
pub fn showing(preview: bool, list: bool, editor: bool, right: super::layout::Right) -> Vec<Pane> {
    use super::layout::Right;
    let mut panes = Vec::new();
    if preview {
        panes.push(Pane::Preview);
    }
    if list {
        panes.push(Pane::Assets);
        panes.push(Pane::Filters);
    }
    if editor {
        panes.push(Pane::Editor);
    }
    if right == Right::Properties {
        panes.push(Pane::Properties);
    }
    panes
}

#[cfg(test)]
mod tests {
    use super::super::layout::Right;
    use super::*;

    #[test]
    fn ap_win_17_f6_walks_the_showing_panes_and_wraps() {
        let both = [Pane::Assets, Pane::Editor];
        assert_eq!(next_pane(None, true, &both), Some(Pane::Assets));
        assert_eq!(next_pane(None, false, &both), Some(Pane::Editor));
        assert_eq!(next_pane(Some(Pane::Assets), true, &both), Some(Pane::Editor));
        assert_eq!(next_pane(Some(Pane::Editor), true, &both), Some(Pane::Assets));
        assert_eq!(next_pane(Some(Pane::Assets), false, &both), Some(Pane::Editor));
        // A hidden pane is skipped: only the editor shows.
        assert_eq!(next_pane(Some(Pane::Assets), true, &[Pane::Editor]), Some(Pane::Editor));
        assert_eq!(next_pane(Some(Pane::Editor), true, &[]), None);
    }

    #[test]
    fn ap_cmd_38_f6_goes_down_the_left_column_then_to_the_editor() {
        // An ordinary asset with a preview: Preview, the list, the Filters, the editor, round again.
        let all = showing(true, true, true, Right::Hidden);
        assert_eq!(all, [Pane::Preview, Pane::Assets, Pane::Filters, Pane::Editor]);
        assert_eq!(next_pane(Some(Pane::Filters), true, &all), Some(Pane::Editor));
        assert_eq!(next_pane(Some(Pane::Editor), true, &all), Some(Pane::Preview));
        assert_eq!(next_pane(Some(Pane::Preview), false, &all), Some(Pane::Editor));
        // An xanim: its preview is in its editor, and its properties panel follows the editor.
        assert_eq!(showing(false, true, true, Right::Properties), [Pane::Assets, Pane::Filters, Pane::Editor, Pane::Properties]);
        // The Preview layout: the list and the Filters are tucked away.
        assert_eq!(showing(true, false, true, Right::Hidden), [Pane::Preview, Pane::Editor]);
        // Nothing open, nothing to preview.
        assert_eq!(showing(false, true, false, Right::Hidden), [Pane::Assets, Pane::Filters]);
    }
}
