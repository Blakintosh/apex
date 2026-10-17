//! What an asset inherits (C# `AssetEditorViewModel.ResolveParentChainValues`, `Unowned`, `EffectiveValues`,
//! `MainViewModel.EffectiveValuesOf`) and how much it changed (C# `AssetRecord.CountSessionChanges`,
//! `MainViewModel.RecountSession`). Both are computed from the current values on demand, so they never go stale.

use ap_gdt::edits::fold_key;

use super::AssetStore;
use crate::record::{KeyChange, RecordId, Values};

impl AssetStore {
    // ── Inheritance (AP-EDT-29, AP-CMP-02) ──────────────────────────────────

    /// `id`'s ancestors nearest first, as far as the chain resolves (by name, preferring `id`'s type), cycles cut.
    pub fn ancestors(&self, id: RecordId) -> Vec<RecordId> {
        let rec = &self.records[id.index()];
        let mut seen = vec![fold_key(&rec.name).into_owned()];
        let mut out = Vec::new();
        let mut cur = id;
        while let Some(parent) = self.records[cur.index()].parent.as_deref() {
            let folded = fold_key(parent).into_owned();
            if seen.contains(&folded) {
                break;
            }
            seen.push(folded);
            let Some(next) = self.find_typed(&rec.type_name, parent) else { break };
            out.push(next);
            cur = next;
        }
        out
    }

    /// Whether every parent up `id`'s chain is loaded (no missing parent, no cycle).
    pub fn chain_resolves(&self, id: RecordId) -> bool {
        let mut seen = vec![fold_key(&self.records[id.index()].name).into_owned()];
        let mut cur = id;
        while let Some(parent) = self.records[cur.index()].parent.as_deref() {
            let folded = fold_key(parent).into_owned();
            if seen.contains(&folded) {
                return false;
            }
            seen.push(folded);
            match self.find_typed(&self.records[id.index()].type_name, parent) {
                Some(next) => cur = next,
                None => return false,
            }
        }
        true
    }

    /// The value `id` inherits for `key`: the nearest ancestor's own value. Computed on demand from the current values,
    /// so it never goes stale (0.4.4's compare cached it, AP-CMP-07).
    pub fn inherited_value(&self, id: RecordId, key: &str) -> Option<&str> {
        self.ancestors(id).into_iter().find_map(|a| self.value(a, key))
    }

    /// What `id` shows for a key it doesn't hold: the inherited value, else the schema default (C# `Unowned`).
    pub fn unowned_value(&self, id: RecordId, key: &str) -> &str {
        match self.inherited_value(id, key) {
            Some(v) => v,
            None => self.default_of(&self.records[id.index()].type_name, key),
        }
    }

    /// Every value `id`'s ancestors give it (nearest wins); `None` for a root asset (C# `ResolveParentChainValues`).
    pub fn parent_chain_values(&self, id: RecordId) -> Option<Values> {
        self.records[id.index()].parent.as_ref()?;
        let mut values = Values::new();
        for a in self.ancestors(id) {
            for (k, v) in self.values(a).iter() {
                if !values.contains_key(k) {
                    values.insert(k, v.clone());
                }
            }
        }
        Some(values)
    }

    /// `id`'s own values over its parent chain's: what the deffile sees (C# `EffectiveValues`). No defaults.
    pub fn effective_values(&self, id: RecordId) -> Values {
        let mut out = self.parent_chain_values(id).unwrap_or_default();
        for (k, v) in self.values(id).iter() {
            out.insert(k, v.clone());
        }
        out
    }

    /// The values the game sees: own, else the nearest ancestor's, else the schema default, for every key any of them
    /// has (C# `EffectiveValuesOf`, what Underive writes). `None` when the chain doesn't resolve.
    pub fn flattened_values(&self, id: RecordId) -> Option<Values> {
        if !self.chain_resolves(id) {
            return None;
        }
        let mut values = self.values(id).clone();
        for a in self.ancestors(id) {
            for (k, v) in self.values(a).iter() {
                if !values.contains_key(k) {
                    values.insert(k, v.clone());
                }
            }
        }
        if let Some(schema) = self.schema(&self.records[id.index()].type_name) {
            for def in &schema.properties {
                if !values.contains_key(&def.key) {
                    values.insert(def.key.as_str(), def.default.clone());
                }
            }
        }
        Some(values)
    }

    // ── Changes ─────────────────────────────────────────────────────────────

    /// The keys of `id` that differ from its session baseline, as a save would write them (the editor's Changed
    /// view, AP-EDT-28). Its extension blocks' changes are in [`AssetStore::extension_changes`].
    pub fn changes(&self, id: RecordId) -> Vec<KeyChange> {
        let rec = &self.records[id.index()];
        rec.contents.changes(self.missing_meaning(id))
    }

    /// `id`'s extension values that differ from what the session started with, per extension id.
    pub fn extension_changes(&self, id: RecordId) -> Vec<(String, KeyChange)> {
        let rec = &self.records[id.index()];
        let Some(x) = &self.gdts[rec.gdt.index()].sidecar else { return Vec::new() };
        let mut out = Vec::new();
        for i in x.blocks_of(&rec.name) {
            let b = &x.blocks[i];
            for c in b.contents.changes(|_| None) {
                out.push((b.extension.clone(), c));
            }
        }
        out
    }

    /// How many changes `id` has this session (its keys and its extension values).
    pub fn change_count(&self, id: RecordId) -> usize {
        self.changed.get(&id).copied().unwrap_or(0)
    }

    /// The session's "N changes": every changed key plus every structural edit not yet saved.
    pub fn session_change_count(&self) -> usize {
        self.ops.len() + self.changed.values().sum::<usize>()
    }

    /// Records with changes, in no particular order.
    pub fn changed_records(&self) -> impl Iterator<Item = RecordId> + '_ {
        self.changed.keys().copied()
    }

    pub(crate) fn count_now(&self, id: RecordId) -> usize {
        let rec = &self.records[id.index()];
        let mut n = rec.contents.changes(self.missing_meaning(id)).len();
        if let Some(x) = &self.gdts[rec.gdt.index()].sidecar {
            for i in x.blocks_of(&rec.name) {
                n += x.blocks[i].contents.changes(|_| None).len();
            }
        }
        n
    }

    /// Recounts `ids` (C# `RecountSession`): a record with changes has session edits.
    pub(crate) fn recount(&mut self, ids: impl IntoIterator<Item = RecordId>) {
        for id in ids {
            let n = self.count_now(id);
            let rec = &mut self.records[id.index()];
            rec.session_edits = n > 0;
            if n > 0 && rec.live {
                self.changed.insert(id, n);
            } else {
                self.changed.remove(&id);
            }
        }
    }

    pub(crate) fn recount_all(&mut self) {
        let ids: Vec<RecordId> = (0..self.records.len() as u32)
            .map(RecordId)
            .filter(|id| self.records[id.index()].contents.baseline.is_some())
            .collect();
        self.recount(ids);
    }
}
