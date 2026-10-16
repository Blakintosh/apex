//! A record's undo history (C# `EditHistory`). Every edit path (the editor, table cells, bulk apply, compare's ◀, Undo
//! all, deffile buttons) records here, so Ctrl+Z reaches all of them and closing a tab keeps its history
//! (AP-UNDO-01). This module is the data; the store writes the values when a step is undone or redone.
//!
//! Continuous edits (scrub ticks, arrow steps) to one key within [`COALESCE_WINDOW_MS`] of the newest step merge into
//! it, and the window slides, so one long scrub is one step (AP-UNDO-02). Time is an argument, never read here.
//!
//! Fixed from 0.4.4: the history is capped at [`MAX_STEPS`] steps per record (the oldest go first); 0.4.4's grew
//! without bound (AP-UNDO-03).

use std::collections::VecDeque;

use ap_gdt::edits::eq_ignore_case;

use crate::record::Timestamp;

/// Consecutive continuous edits to one key closer together than this are one step.
pub const COALESCE_WINDOW_MS: u64 = 1200;

/// The most undo steps a record keeps. Generous: a step is a few strings, and a thousand edits to one asset is a long
/// session.
pub const MAX_STEPS: usize = 1000;

/// Ties the steps one operation pushed onto several records' histories (a table bulk apply), so the view that made
/// them can undo the operation as a whole (AP-UNDO-08).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BatchId(pub u64);

/// One key's value before and after a write (`None`: the key was absent).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyChange {
    pub key: String,
    pub before: Option<String>,
    pub after: Option<String>,
    /// The extension whose data this is (the asset's block in its GDT's `.gdtx`); `None` for the GDT. The GDT is looked
    /// up when the step runs, so the change follows an asset that moved since (AP-UNDO-11).
    pub extension: Option<String>,
}

impl PropertyChange {
    pub fn new(key: impl Into<String>, before: Option<String>, after: Option<String>) -> Self {
        PropertyChange { key: key.into(), before, after, extension: None }
    }
}

/// One undo step on one record.
#[derive(Clone, Debug)]
pub struct EditStep {
    pub changes: Vec<PropertyChange>,
    pub batch: Option<BatchId>,
    /// The key a run of continuous edits is coalescing into; `None` once the step is closed.
    coalesce: Option<String>,
    at: Timestamp,
}

impl EditStep {
    /// When the step was made (or last extended). Redo doesn't move it.
    pub fn at(&self) -> Timestamp {
        self.at
    }
}

/// A record's undo and redo stacks.
#[derive(Clone, Debug, Default)]
pub struct History {
    undo: VecDeque<EditStep>,
    redo: Vec<EditStep>,
    last_undo_at: Timestamp,
}

impl History {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn next_undo(&self) -> Option<&EditStep> {
        self.undo.back()
    }

    pub fn next_redo(&self) -> Option<&EditStep> {
        self.redo.last()
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// When a step was last undone here: redo takes back whichever undo (this record's or a placement's) was newest.
    pub fn last_undo_at(&self) -> Timestamp {
        self.last_undo_at
    }

    /// Records one key's edit (already written). A `continuous` edit merges into a run of such edits to the same key
    /// (ignoring case) whose newest step is less than [`COALESCE_WINDOW_MS`] old; anything else is a step of its own.
    /// Clears redo.
    pub(crate) fn record_edit(&mut self, change: PropertyChange, continuous: bool, now: Timestamp) {
        self.record_edit_in(change, continuous, None, now);
    }

    /// [`History::record_edit`] for an edit made by an operation that tracks its own steps (a table cell): the step
    /// carries `batch`, and a continuous run merges only into a step of the same batch.
    pub(crate) fn record_edit_in(
        &mut self,
        change: PropertyChange,
        continuous: bool,
        batch: Option<BatchId>,
        now: Timestamp,
    ) {
        self.redo.clear();
        if continuous
            && let Some(last) = self.undo.back_mut()
            && last.batch == batch
            && let Some(k) = &last.coalesce
            && eq_ignore_case(k, &change.key)
            && now.since(last.at) < COALESCE_WINDOW_MS
            && let Some(first) = last.changes.first_mut()
        {
            first.after = change.after;
            last.at = now;
            return;
        }
        let coalesce = continuous.then(|| change.key.clone());
        self.push(EditStep { changes: vec![change], batch, coalesce, at: now });
    }

    /// Records a multi-key step (already written) that never merges with its neighbours (AP-UNDO-04). An empty step is
    /// not recorded.
    pub(crate) fn record_step(&mut self, changes: Vec<PropertyChange>, batch: Option<BatchId>, now: Timestamp) {
        if changes.is_empty() {
            return;
        }
        self.push(EditStep { changes, batch, coalesce: None, at: now });
        self.redo.clear();
    }

    fn push(&mut self, step: EditStep) {
        self.undo.push_back(step);
        while self.undo.len() > MAX_STEPS {
            self.undo.pop_front();
        }
    }

    /// Forgets every step (Discard all: there is nothing left to undo to).
    pub(crate) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Takes the newest step for undoing; the caller writes each change's `before` (newest change first) and hands the
    /// step to [`History::push_redo`].
    pub(crate) fn take_undo(&mut self, now: Timestamp) -> Option<EditStep> {
        let mut step = self.undo.pop_back()?;
        self.last_undo_at = now;
        step.coalesce = None;
        Some(step)
    }

    pub(crate) fn push_redo(&mut self, step: EditStep) {
        self.redo.push(step);
    }

    /// Takes the newest undone step for redoing; the caller writes each `after` and hands it to
    /// [`History::push_undone`].
    pub(crate) fn take_redo(&mut self) -> Option<EditStep> {
        self.redo.pop()
    }

    pub(crate) fn push_undone(&mut self, step: EditStep) {
        self.push(step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(key: &str, before: Option<&str>, after: Option<&str>) -> PropertyChange {
        PropertyChange::new(key, before.map(str::to_owned), after.map(str::to_owned))
    }

    #[test]
    fn ap_undo_02_continuous_edits_to_one_key_merge_and_the_window_slides() {
        let mut h = History::default();
        h.record_edit(change("damage", Some("1"), Some("2")), true, Timestamp(0));
        h.record_edit(change("DAMAGE", Some("2"), Some("3")), true, Timestamp(1000));
        h.record_edit(change("damage", Some("3"), Some("4")), true, Timestamp(2100));
        assert_eq!(h.undo_len(), 1);
        let step = h.next_undo().unwrap();
        assert_eq!(step.changes[0].before.as_deref(), Some("1"));
        assert_eq!(step.changes[0].after.as_deref(), Some("4"));
        assert_eq!(step.at(), Timestamp(2100));
        // 1,200 ms after the newest tick is a new step.
        h.record_edit(change("damage", Some("4"), Some("5")), true, Timestamp(3300));
        assert_eq!(h.undo_len(), 2);
    }

    #[test]
    fn ap_undo_02_typed_commits_and_other_keys_are_steps_of_their_own() {
        let mut h = History::default();
        h.record_edit(change("a", None, Some("1")), false, Timestamp(0));
        h.record_edit(change("a", Some("1"), Some("2")), true, Timestamp(10));
        h.record_edit(change("b", None, Some("1")), true, Timestamp(20));
        h.record_edit(change("a", Some("2"), Some("3")), false, Timestamp(30));
        assert_eq!(h.undo_len(), 4);
    }

    #[test]
    fn ap_undo_03_a_new_edit_clears_redo() {
        let mut h = History::default();
        h.record_edit(change("a", None, Some("1")), false, Timestamp(0));
        let step = h.take_undo(Timestamp(5)).unwrap();
        h.push_redo(step);
        assert!(h.can_redo());
        assert_eq!(h.last_undo_at(), Timestamp(5));
        h.record_edit(change("b", None, Some("1")), false, Timestamp(9));
        assert!(!h.can_redo());
    }

    #[test]
    fn ap_undo_04_multi_key_steps_never_merge_and_empty_ones_are_dropped() {
        let mut h = History::default();
        h.record_step(vec![change("a", None, Some("1")), change("b", None, Some("2"))], None, Timestamp(0));
        h.record_edit(change("a", Some("1"), Some("2")), true, Timestamp(1));
        h.record_step(Vec::new(), None, Timestamp(2));
        assert_eq!(h.undo_len(), 2);
    }

    #[test]
    fn ap_undo_04_an_undone_step_stops_coalescing() {
        let mut h = History::default();
        h.record_edit(change("a", None, Some("1")), true, Timestamp(0));
        let step = h.take_undo(Timestamp(1)).unwrap();
        h.push_redo(step);
        let step = h.take_redo().unwrap();
        h.push_undone(step);
        h.record_edit(change("a", Some("1"), Some("2")), true, Timestamp(2));
        assert_eq!(h.undo_len(), 2);
    }

    #[test]
    fn ap_undo_fix_history_is_capped_per_record() {
        let mut h = History::default();
        for i in 0..(MAX_STEPS as u64 + 50) {
            h.record_edit(change("a", None, Some(&i.to_string())), false, Timestamp(i));
        }
        assert_eq!(h.undo_len(), MAX_STEPS);
        // The oldest went first.
        let mut oldest = None;
        while let Some(s) = h.take_undo(Timestamp(0)) {
            oldest = s.changes[0].after.clone();
        }
        assert_eq!(oldest.as_deref(), Some("50"));
    }
}
