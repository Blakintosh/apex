//! Editor tabs (AP-EDT): one preview slot that the next preview open replaces in place, kept tabs, recency order for
//! Ctrl+Tab and the overflow list, and Back/Forward history. Plain data; the workbench draws it with `TabStrip`.

use ap_model::record::RecordId;

/// Back/Forward keeps this many visits (AP-EDT).
pub const HISTORY_CAP: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tab {
    pub id: RecordId,
    /// The replaceable preview tab (italic title).
    pub preview: bool,
}

#[derive(Default, Debug)]
pub struct Tabs {
    pub open: Vec<Tab>,
    pub active: Option<usize>,
    /// Newest first: Ctrl+Tab's order and the overflow list's.
    mru: Vec<RecordId>,
    back: Vec<RecordId>,
    forward: Vec<RecordId>,
    /// While Ctrl+Tab walks, the order frozen at its start and where the walk is.
    walk: Option<(Vec<RecordId>, usize)>,
}

impl Tabs {
    pub fn active_id(&self) -> Option<RecordId> {
        self.active.and_then(|i| self.open.get(i)).map(|t| t.id)
    }

    pub fn mru(&self) -> &[RecordId] {
        &self.mru
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    /// Where Back would go, and Forward (the asset a tooltip names, AP-EDT-07).
    pub fn back_target(&self) -> Option<RecordId> {
        self.back.last().copied()
    }

    pub fn forward_target(&self) -> Option<RecordId> {
        self.forward.last().copied()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// Opens `id`: activates its tab if open (a kept open pins a preview tab), otherwise replaces the preview tab in
    /// place (preview) or appends a tab at the END of the strip (kept, or a preview with no preview tab to replace),
    /// as 0.4.4's `OpenTabs.Add` does.
    pub fn open(&mut self, id: RecordId, preview: bool) {
        let before = self.active_id();
        if let Some(i) = self.open.iter().position(|t| t.id == id) {
            if !preview {
                self.open[i].preview = false;
            }
            self.activate(i);
        } else if let Some(i) = self.open.iter().position(|t| t.preview).filter(|_| preview) {
            // The replaced tab is gone from the strip, so from the recency order too (a stale entry would make
            // Ctrl+Tab land on nothing and log a Back to a tab that isn't there). Back keeps it: it was visited.
            let replaced = self.open[i].id;
            self.mru.retain(|m| *m != replaced);
            self.open[i] = Tab { id, preview: true };
            self.activate(i);
        } else {
            self.open.push(Tab { id, preview });
            self.activate(self.open.len() - 1);
        }
        self.record_visit(before);
    }

    /// Pins the active tab (an edit, a deffile button, an anim edit, or landing on it with Ctrl+Tab).
    pub fn pin_active(&mut self) {
        if let Some(i) = self.active {
            self.open[i].preview = false;
        }
    }

    /// Closes tab `index`; the tab to its right becomes active, else the one to its left. Not a visit.
    pub fn close(&mut self, index: usize) {
        if index >= self.open.len() {
            return;
        }
        let id = self.open.remove(index).id;
        self.mru.retain(|m| *m != id);
        self.active = match self.active {
            _ if self.open.is_empty() => None,
            Some(a) if a == index => Some(index.min(self.open.len() - 1)),
            Some(a) if a > index => Some(a - 1),
            other => other,
        };
        if let Some(a) = self.active {
            self.touch(self.open[a].id);
        }
    }

    /// Closes every tab but `keep`, which becomes the active one. Not a visit: nothing goes on Back, whichever tab was
    /// active (the tabs that closed are not places the user went by this).
    pub fn close_others(&mut self, keep: usize) {
        if let Some(tab) = self.open.get(keep).copied() {
            self.open = vec![tab];
            self.mru = vec![tab.id];
            self.active = Some(0);
            self.walk = None;
        }
    }

    /// Closes every tab of a record that's gone (deleted, or dropped by a reload).
    pub fn forget(&mut self, id: RecordId) {
        while let Some(i) = self.open.iter().position(|t| t.id == id) {
            self.close(i);
        }
        self.back.retain(|b| *b != id);
        self.forward.retain(|f| *f != id);
    }

    /// Selects tab `index` (a click or the strip's keys): a visit.
    pub fn select(&mut self, index: usize) {
        let before = self.active_id();
        if index < self.open.len() {
            self.activate(index);
            self.record_visit(before);
        }
    }

    /// Ctrl+Tab (`forward`) or Ctrl+Shift+Tab: walks the recency order frozen when the walk began. Not a visit until
    /// it ends; landing on a preview tab pins it.
    pub fn cycle(&mut self, forward: bool) {
        if self.open.len() < 2 {
            return;
        }
        // Only tabs that are open: the order is frozen for the walk, so it must not hold one that isn't.
        let frozen: Vec<RecordId> = self.mru.iter().copied().filter(|id| self.open.iter().any(|t| t.id == *id)).collect();
        let (order, at) = self.walk.get_or_insert((frozen, 0));
        let n = order.len();
        if n == 0 {
            return;
        }
        *at = if forward { (*at + 1) % n } else { (*at + n - 1) % n };
        let id = order[*at];
        if let Some(i) = self.open.iter().position(|t| t.id == id) {
            self.active = Some(i);
        }
    }

    /// Ctrl released (or the window lost focus): the walk ends where it landed, which becomes a visit.
    pub fn end_cycle(&mut self) {
        if let Some((order, at)) = self.walk.take()
            && let Some(&start) = order.first()
            && order.get(at) != Some(&start)
        {
            self.pin_active();
            if let Some(id) = self.active_id() {
                self.touch(id);
            }
            push_capped(&mut self.back, start);
            self.forward.clear();
        }
    }

    /// Alt+← : the previous visit, skipping ones whose asset is gone (`exists`). Opens it as a preview.
    pub fn back(&mut self, exists: impl Fn(RecordId) -> bool) -> Option<RecordId> {
        while let Some(id) = self.back.pop() {
            if exists(id) {
                if let Some(cur) = self.active_id() {
                    push_capped(&mut self.forward, cur);
                }
                self.open_without_visit(id);
                return Some(id);
            }
        }
        None
    }

    /// Alt+→ : the next visit, skipping gone ones.
    pub fn forward(&mut self, exists: impl Fn(RecordId) -> bool) -> Option<RecordId> {
        while let Some(id) = self.forward.pop() {
            if exists(id) {
                if let Some(cur) = self.active_id() {
                    push_capped(&mut self.back, cur);
                }
                self.open_without_visit(id);
                return Some(id);
            }
        }
        None
    }

    fn open_without_visit(&mut self, id: RecordId) {
        let (back, forward) = (std::mem::take(&mut self.back), std::mem::take(&mut self.forward));
        self.open(id, true);
        self.back = back;
        self.forward = forward;
    }

    fn activate(&mut self, index: usize) {
        self.active = Some(index);
        self.walk = None;
        self.touch(self.open[index].id);
    }

    fn touch(&mut self, id: RecordId) {
        self.mru.retain(|m| *m != id);
        self.mru.insert(0, id);
    }

    /// A change of active asset is a visit: the previous one goes on Back and Forward clears.
    fn record_visit(&mut self, before: Option<RecordId>) {
        if let Some(prev) = before
            && Some(prev) != self.active_id()
        {
            push_capped(&mut self.back, prev);
            self.forward.clear();
        }
    }
}

fn push_capped(stack: &mut Vec<RecordId>, id: RecordId) {
    if stack.last() != Some(&id) {
        stack.push(id);
    }
    if stack.len() > HISTORY_CAP {
        stack.remove(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(i: u32) -> RecordId {
        RecordId::from_index(i as usize)
    }

    #[test]
    fn ap_edt_preview_tab_is_replaced_in_place_and_a_kept_open_pins_it() {
        let mut t = Tabs::default();
        t.open(r(1), false);
        t.open(r(2), true);
        t.open(r(3), true);
        assert_eq!(t.open.iter().map(|x| x.id).collect::<Vec<_>>(), vec![r(1), r(3)]);
        assert!(t.open[1].preview);
        t.open(r(3), false);
        assert!(!t.open[1].preview);
        t.open(r(4), true);
        assert_eq!(t.open.len(), 3);
    }

    #[test]
    fn ap_edt_closing_activates_the_right_neighbour_else_the_left() {
        let mut t = Tabs::default();
        for i in 1..=3 {
            t.open(r(i), false);
        }
        t.select(1);
        t.close(1);
        assert_eq!(t.active_id(), Some(r(3)));
        t.close(1);
        assert_eq!(t.active_id(), Some(r(1)));
        t.close(0);
        assert_eq!(t.active_id(), None);
    }

    #[test]
    fn ap_edt_ctrl_tab_walk_ends_on_release_pins_and_records_a_visit() {
        let mut t = Tabs::default();
        for i in 1..=3 {
            t.open(r(i), false);
        }
        t.open(r(4), true);
        // Walking does not record a visit.
        let visits = t.back.len();
        t.cycle(true);
        assert_eq!(t.back.len(), visits);
        let landed = t.active_id();
        assert_ne!(landed, Some(r(4)));
        t.end_cycle();
        assert_eq!(t.active_id(), landed);
        assert_eq!(t.back.len(), visits + 1);
        // A second end (Ctrl up again, then focus lost) is harmless.
        t.end_cycle();
        assert_eq!(t.back(|_| true), Some(r(4)));
    }

    #[test]
    fn ap_edt_back_and_forward_walk_visits_and_skip_gone_assets() {
        let mut t = Tabs::default();
        for i in 1..=3 {
            t.open(r(i), false);
        }
        assert_eq!(t.back(|id| id != r(2)), Some(r(1)));
        assert_eq!(t.forward(|_| true), Some(r(3)));
        assert!(!t.can_go_forward());
    }

    #[test]
    fn ap_edt_02_a_preview_pins_on_an_edit_or_when_ctrl_tab_lands_on_it() {
        let mut t = Tabs::default();
        t.open(r(1), true);
        assert!(t.open[0].preview);
        // An edit, a deffile button or an anim edit pins the active tab.
        t.pin_active();
        assert!(!t.open[0].preview);
        // Ctrl+Tab landing on a preview tab pins it when Ctrl is released.
        let mut t = Tabs::default();
        t.open(r(1), false);
        t.open(r(2), true);
        t.select(0);
        t.cycle(true);
        assert_eq!(t.active_id(), Some(r(2)));
        assert!(t.open[1].preview, "still a preview while the walk runs");
        t.end_cycle();
        assert!(!t.open[1].preview);
    }

    #[test]
    fn ap_edt_03_closing_a_tab_is_not_a_visit() {
        let mut t = Tabs::default();
        for i in 1..=3 {
            t.open(r(i), false);
        }
        // Back holds r1 and r2 (the visits that led to r3).
        t.close(2);
        assert_eq!(t.active_id(), Some(r(2)), "the left neighbour takes over");
        assert!(!t.can_go_forward());
        assert_eq!(t.back(|_| true), Some(r(2)));
        assert_eq!(t.back(|_| true), Some(r(1)));
        assert_eq!(t.back(|_| true), None);
    }

    #[test]
    fn ap_edt_35_references_and_quick_open_are_previews_and_new_tabs_are_kept() {
        let mut t = Tabs::default();
        t.open(r(1), true);
        assert!(t.open[0].preview);
        t.open(r(2), true);
        assert_eq!((t.open.len(), t.open[0].id, t.open[0].preview), (1, r(2), true), "replaced in place");
        t.open(r(3), false);
        assert_eq!(t.open.len(), 2);
        assert!(!t.open[1].preview, "New tab opens kept");
        assert!(t.open[0].preview, "a kept open leaves the preview alone");
    }

    #[test]
    fn ap_edt_35_a_new_kept_tab_appends_at_the_end_even_when_another_tab_is_active() {
        let mut t = Tabs::default();
        for i in 1..=3 {
            t.open(r(i), false);
        }
        t.select(0);
        t.open(r(4), false);
        assert_eq!(t.open.iter().map(|x| x.id).collect::<Vec<_>>(), vec![r(1), r(2), r(3), r(4)]);
        assert_eq!(t.active_id(), Some(r(4)));
    }

    #[test]
    fn ap_edt_35_a_new_preview_with_no_preview_tab_appends_at_the_end() {
        let mut t = Tabs::default();
        t.open(r(1), false);
        t.open(r(2), false);
        t.select(0);
        t.open(r(3), true);
        assert_eq!(t.open.iter().map(|x| x.id).collect::<Vec<_>>(), vec![r(1), r(2), r(3)]);
        assert!(t.open[2].preview);
        assert_eq!(t.active_id(), Some(r(3)));
    }

    #[test]
    fn ap_edt_35_a_preview_replaces_the_preview_tab_in_place_wherever_it_sits() {
        let mut t = Tabs::default();
        t.open(r(1), true);
        t.open(r(2), false);
        t.open(r(3), false);
        t.select(2);
        t.open(r(4), true);
        assert_eq!(t.open.iter().map(|x| x.id).collect::<Vec<_>>(), vec![r(4), r(2), r(3)]);
        assert!(t.open[0].preview);
        assert_eq!(t.active_id(), Some(r(4)));
    }

    #[test]
    fn ap_edt_37_the_recency_order_is_newest_first_and_a_replaced_preview_leaves_it() {
        let mut t = Tabs::default();
        for i in 1..=3 {
            t.open(r(i), false);
        }
        assert_eq!(t.mru(), &[r(3), r(2), r(1)]);
        t.select(0);
        assert_eq!(t.mru(), &[r(1), r(3), r(2)]);
        let mut t = Tabs::default();
        t.open(r(1), false);
        t.open(r(2), true);
        assert_eq!(t.mru(), &[r(2), r(1)]);
        t.open(r(3), true);
        assert_eq!(t.mru(), &[r(3), r(1)], "the replaced preview's id is gone");
    }

    #[test]
    fn ap_edt_history_is_capped() {
        let mut t = Tabs::default();
        for i in 0..150 {
            t.open(r(i), true);
        }
        assert_eq!(t.back.len(), HISTORY_CAP);
    }

    #[test]
    fn ap_cmd_34_a_replaced_preview_leaves_the_recency_order_so_ctrl_tab_still_walks() {
        let mut t = Tabs::default();
        t.open(r(1), false);
        t.open(r(2), true);
        t.open(r(3), true); // replaces 2
        assert!(!t.mru().contains(&r(2)), "{:?}", t.mru());
        t.cycle(true);
        assert_eq!(t.active_id(), Some(r(1)));
        t.end_cycle();
        // One Back: to 3, the tab it left. Not to the replaced 2 by a stale step.
        assert_eq!(t.back(|_| true), Some(r(3)));
    }

    #[test]
    fn ap_cmd_34_a_walk_never_lands_on_a_tab_that_is_not_open() {
        let mut t = Tabs::default();
        for i in 1..=3 {
            t.open(r(i), false);
        }
        // A stale entry that got in some other way.
        t.mru.insert(1, r(9));
        t.cycle(true);
        assert_ne!(t.active_id(), Some(r(9)));
        assert!(t.open.iter().any(|x| Some(x.id) == t.active_id()));
        assert_eq!(t.active_id(), Some(r(2)));
    }

    #[test]
    fn ap_edt_04_close_other_tabs_is_not_a_visit() {
        let mut t = Tabs::default();
        for i in 1..=3 {
            t.open(r(i), false);
        }
        let back = t.back.clone();
        // From the tab menu of a tab that isn't the active one.
        t.close_others(0);
        assert_eq!(t.active_id(), Some(r(1)));
        assert_eq!(t.back, back);
        assert_eq!(t.mru(), &[r(1)]);
        assert!(!t.can_go_forward());
    }

    #[test]
    fn ap_cmd_34_next_tab_from_the_palette_is_one_step_that_ends_at_once() {
        let mut t = Tabs::default();
        for i in 1..=3 {
            t.open(r(i), false);
        }
        // The palette runs Next tab then ends the walk, as no Ctrl is held to let go of.
        t.cycle(true);
        t.end_cycle();
        assert_eq!(t.active_id(), Some(r(2)));
        assert_eq!(t.mru()[0], r(2));
        // The next press starts a new walk from where this one landed, not from the old frozen order.
        t.cycle(true);
        t.end_cycle();
        assert_eq!(t.active_id(), Some(r(3)));
        // Each step was a visit: Back goes 3 -> 2 -> 3's predecessors in turn.
        assert_eq!(t.back(|_| true), Some(r(2)));
    }

    #[test]
    fn ap_edt_ctrl_tab_walks_recency_frozen_then_records_one_visit() {
        let mut t = Tabs::default();
        for i in 1..=3 {
            t.open(r(i), false);
        }
        // Recency: 3, 2, 1.
        t.cycle(true);
        assert_eq!(t.active_id(), Some(r(2)));
        t.cycle(true);
        assert_eq!(t.active_id(), Some(r(1)));
        t.end_cycle();
        assert_eq!(t.mru()[0], r(1));
        assert_eq!(t.back(|_| true), Some(r(3)));
    }
}
