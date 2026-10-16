//! The Explorer's rows, built from the document without any window or entity (so the tests build them too): the tree in
//! either grouping, derived assets nested under their parent (AP-BRW-12), the Pinned section (AP-BRW-13), and one GDT's
//! block rebuilt in place (AP-BRW-15).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use ap_model::query;
use ap_model::record::{GdtId, RecordId};
use titanium::prelude::*;

use super::Grouping;
use crate::document::Document;

/// The assets a group row stands for, so its ● and ⚠ can be worked out again whenever it is drawn (a group that is
/// folded still tells that something in it changed or has problems).
#[derive(Clone, Debug)]
pub(super) enum Members {
    /// Every asset of the GDT (an unfiltered tree: nothing is copied).
    Gdt(GdtId),
    /// These assets (a filtered tree, a type).
    Ids(Rc<Vec<RecordId>>),
}

#[derive(Clone, Debug)]
pub(super) enum Row {
    /// A section heading over the rows below it: "Pinned", "All assets" (AP-BRW-13).
    Heading(SharedString),
    /// A GDT, or a type inside one (`gdt` set, key `t:`), or a type of the by-type tree (`gdt` unset, key `T:`).
    Group {
        key: String,
        label: SharedString,
        depth: u8,
        count: usize,
        gdt: Option<GdtId>,
        tip: Option<SharedString>,
        /// A GDT that holds one type says which, after its name (AP-BRW-10).
        suffix: Option<SharedString>,
        pinned: bool,
        open: bool,
        members: Members,
    },
    Asset {
        id: RecordId,
        depth: u8,
        suffix: Option<SharedString>,
        matched: Option<Range<usize>>,
        /// Derived assets sit under this one: `Some(folded)` (AP-BRW-12).
        kids: Option<bool>,
        /// The row in the Pinned section (a second row for an asset that is also in the tree).
        pinned_entry: bool,
        /// Keeps the chevron's room (every asset of a tree, so derived ones line up).
        slot: bool,
    },
    /// A shipped asset the stock index found (stock/): after the local rows of a name search.
    Stock { hit: ap_stock::StockHit, matched: Option<Range<usize>> },
}

/// What a build reads.
pub(super) struct Tree<'a> {
    pub doc: &'a Document,
    /// The assets a filter found; `None` is no filter (every asset).
    pub hits: Option<&'a HashSet<RecordId>>,
    pub grouping: Grouping,
    pub expanded: &'a HashSet<String>,
    /// Derived assets the user folded.
    pub folded: &'a HashSet<RecordId>,
    /// A filtered result of at most this many assets opens its groups.
    pub auto_limit: usize,
}

impl Tree<'_> {
    fn auto_on(&self) -> bool {
        self.hits.is_some_and(|h| h.len() <= self.auto_limit)
    }

    fn short_gdt(&self, id: RecordId) -> SharedString {
        let store = &self.doc.store;
        query::short_gdt(store.gdt(store.record(id).gdt()).name()).to_owned().into()
    }
}

fn is_open(expanded: &HashSet<String>, auto: &HashSet<String>, key: &str) -> bool {
    expanded.contains(key) || auto.contains(key)
}

/// The key of a GDT's row.
pub(super) fn gdt_key(name: &str) -> String {
    format!("g:{name}")
}

/// The whole tree: the Pinned section when nothing filters, then the groups.
pub(super) fn build(t: &Tree<'_>, auto: &mut HashSet<String>) -> Vec<Row> {
    let mut rows = Vec::new();
    if t.hits.is_none() && !t.doc.nav.pinned.is_empty() {
        rows.push(Row::Heading("Pinned".into()));
        for name in &t.doc.nav.pinned {
            if let Some(id) = t.doc.store.find(name) {
                rows.push(Row::Asset {
                    id,
                    depth: 0,
                    suffix: Some(t.short_gdt(id)),
                    matched: None,
                    kids: None,
                    pinned_entry: true,
                    slot: true,
                });
            }
        }
        rows.push(Row::Heading("All assets".into()));
    }
    match t.grouping {
        Grouping::Gdt => build_by_gdt(t, auto, &mut rows),
        Grouping::Type => build_by_type(t, auto, &mut rows),
    }
    rows
}

/// Type → asset (AP-BRW-11): types in ordinal order, assets by name ignoring case, each with its GDT's short name as a
/// faint suffix.
fn build_by_type(t: &Tree<'_>, auto: &mut HashSet<String>, rows: &mut Vec<Row>) {
    let auto_on = t.auto_on();
    let mut by_type: BTreeMap<&str, Vec<RecordId>> = BTreeMap::new();
    for (id, rec) in t.doc.store.records() {
        if t.hits.is_none_or(|h| h.contains(&id)) {
            by_type.entry(rec.type_name()).or_default().push(id);
        }
    }
    for (kind, mut ids) in by_type {
        let key = format!("T:{kind}");
        if auto_on {
            auto.insert(key.clone());
        }
        let open = is_open(t.expanded, auto, &key);
        rows.push(Row::Group {
            key,
            label: kind.to_string().into(),
            depth: 0,
            count: ids.len(),
            gdt: None,
            tip: None,
            suffix: None,
            pinned: false,
            open,
            members: Members::Ids(Rc::new(ids.clone())),
        });
        if open {
            ids.sort_by(|a, b| {
                ap_gdf::ci::cmp_ignore_case(t.doc.store.record(*a).name(), t.doc.store.record(*b).name())
            });
            nest(t, &ids, 1, &|id| Some(t.short_gdt(id)), rows);
        }
    }
}

/// GDT → type → asset. A GDT holding one type lists its assets directly and names the type after its own name. Pinned
/// GDTs lead (AP-BRW-13).
fn build_by_gdt(t: &Tree<'_>, auto: &mut HashSet<String>, rows: &mut Vec<Row>) {
    let mut gdts: Vec<_> = t.doc.store.gdts().filter(|(_, g)| g.is_live()).collect();
    gdts.sort_by_key(|(_, g)| !t.doc.nav.is_gdt_pinned(g.name()));
    for (gid, _) in gdts {
        gdt_block(t, auto, gid, rows);
    }
}

/// One GDT's rows: its own, then (when open) its types and assets. Nothing when a filter found none of its assets.
pub(super) fn gdt_block(t: &Tree<'_>, auto: &mut HashSet<String>, gid: GdtId, rows: &mut Vec<Row>) {
    let store = &t.doc.store;
    let gdt = store.gdt(gid);
    let assets: Vec<RecordId> =
        gdt.assets().iter().copied().filter(|id| t.hits.is_none_or(|h| h.contains(id))).collect();
    if t.hits.is_some() && assets.is_empty() {
        return;
    }
    let auto_on = t.auto_on();
    let key = gdt_key(gdt.name());
    if auto_on {
        auto.insert(key.clone());
    }
    let open = is_open(t.expanded, auto, &key);
    let mut types: Vec<&str> = assets.iter().map(|&id| store.record(id).type_name()).collect();
    types.sort_unstable();
    types.dedup();
    rows.push(Row::Group {
        key,
        label: query::short_gdt(gdt.name()).to_string().into(),
        depth: 0,
        count: assets.len(),
        gdt: Some(gid),
        tip: Some(gdt.name().to_string().into()),
        suffix: (types.len() == 1).then(|| types[0].to_string().into()),
        pinned: t.doc.nav.is_gdt_pinned(gdt.name()),
        open,
        members: if t.hits.is_none() { Members::Gdt(gid) } else { Members::Ids(Rc::new(assets.clone())) },
    });
    if !open {
        return;
    }
    if types.len() <= 1 {
        nest(t, &assets, 1, &|_| None, rows);
        return;
    }
    for kind in types {
        let of_kind: Vec<RecordId> =
            assets.iter().copied().filter(|&id| store.record(id).type_name() == kind).collect();
        let tkey = format!("t:{}:{}", gdt.name(), kind);
        if auto_on {
            auto.insert(tkey.clone());
        }
        let topen = is_open(t.expanded, auto, &tkey);
        rows.push(Row::Group {
            key: tkey,
            label: kind.to_string().into(),
            depth: 1,
            count: of_kind.len(),
            gdt: Some(gid),
            tip: None,
            suffix: None,
            pinned: false,
            open: topen,
            members: Members::Ids(Rc::new(of_kind.clone())),
        });
        if topen {
            nest(t, &of_kind, 2, &|_| None, rows);
        }
    }
}

/// Lists `ids` with each derived asset directly under its parent when both are in the list (AP-BRW-12): matched by
/// name ignoring case, never under itself, down a whole derivation chain; roots and orphans sit at `depth`, and a
/// parent's derived assets show until it is folded. Assets caught in a derivation loop (each the other's parent) have
/// no root to hang from: they are listed at `depth` rather than lost (`ap_brw_fix_a_derivation_loop_still_lists_its_assets`).
pub(super) fn nest(
    t: &Tree<'_>,
    ids: &[RecordId],
    depth: u8,
    suffix: &dyn Fn(RecordId) -> Option<SharedString>,
    out: &mut Vec<Row>,
) {
    let store = &t.doc.store;
    let lower = |s: &str| s.to_ascii_lowercase();
    let mut by_name: HashMap<String, RecordId> = HashMap::with_capacity(ids.len());
    for &id in ids {
        by_name.insert(lower(store.record(id).name()), id);
    }
    let mut kids: HashMap<RecordId, Vec<RecordId>> = HashMap::new();
    let mut roots: Vec<RecordId> = Vec::new();
    for &id in ids {
        match store.record(id).parent().and_then(|p| by_name.get(&lower(p)).copied()) {
            Some(parent) if parent != id => kids.entry(parent).or_default().push(id),
            _ => roots.push(id),
        }
    }
    let mut seen: HashSet<RecordId> = HashSet::with_capacity(ids.len());
    // A stack, so a chain a thousand deep does not recurse a thousand frames. Under a folded parent the derived
    // assets are visited (so none is taken for part of a loop) but not listed.
    let walk = |root: RecordId, out: &mut Vec<Row>, seen: &mut HashSet<RecordId>| {
        let mut stack: Vec<(RecordId, u8, bool)> = vec![(root, depth, true)];
        while let Some((id, d, shown)) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            let children = kids.get(&id);
            let folded = t.folded.contains(&id);
            if shown {
                out.push(Row::Asset {
                    id,
                    depth: d,
                    suffix: suffix(id),
                    matched: None,
                    kids: children.map(|_| folded),
                    pinned_entry: false,
                    slot: true,
                });
            }
            if let Some(children) = children {
                for &kid in children.iter().rev() {
                    stack.push((kid, d + 1, shown && !folded));
                }
            }
        }
    };
    for root in roots {
        walk(root, out, &mut seen);
    }
    for &id in ids {
        if !seen.contains(&id) {
            walk(id, out, &mut seen);
        }
    }
}

/// Where a GDT's block of rows ends: before the next group at the top level (or heading).
fn block_end(rows: &[Row], start: usize) -> usize {
    rows[start + 1..]
        .iter()
        .position(|r| matches!(r, Row::Group { depth: 0, .. } | Row::Heading(_)))
        .map_or(rows.len(), |n| start + 1 + n)
}

/// After a single-asset change (new, duplicate, rename, delete) in the plain unfiltered GDT tree: rebuilds the rows of
/// only the GDTs it touched and splices them into `rows`, so the other groups, their expansion and the scroll stay as
/// they are (AP-BRW-15). A GDT created for the asset is added last. The caller falls back to [`build`] whenever the
/// result could differ elsewhere: a filter, another grouping, or a pinned name involved.
pub(super) fn splice_gdts(rows: &mut Vec<Row>, t: &Tree<'_>, auto: &mut HashSet<String>, gdts: &[GdtId]) {
    for &gid in gdts {
        let gdt = t.doc.store.gdt(gid);
        let key = gdt_key(gdt.name());
        let at = rows.iter().position(|r| matches!(r, Row::Group { key: k, depth: 0, .. } if *k == key));
        let mut fresh = Vec::new();
        if gdt.is_live() {
            gdt_block(t, auto, gid, &mut fresh);
        }
        match at {
            Some(start) => {
                let end = block_end(rows, start);
                rows.splice(start..end, fresh);
            }
            None => rows.extend(fresh),
        }
    }
}

/// The marks of a group row: ● something under it changed this session, ⚠ something under it has problems (AP-BRW-26,
/// AP-BRW-27). Worked out each time the row is drawn, so a folded group is never out of date.
pub(super) fn group_marks(doc: &Document, members: &Members) -> (bool, bool) {
    let store = &doc.store;
    let any_problem = !doc.problems.is_empty();
    let mut changed = false;
    let mut problem = false;
    let mut visit = |id: RecordId| {
        changed = changed || store.record(id).has_session_edits();
        problem = problem || (any_problem && doc.problems.contains(&id));
        changed && (problem || !any_problem)
    };
    match members {
        Members::Gdt(g) => {
            for &id in store.gdt(*g).assets() {
                if visit(id) {
                    break;
                }
            }
        }
        Members::Ids(ids) => {
            for &id in ids.iter() {
                if visit(id) {
                    break;
                }
            }
        }
    }
    (changed, problem)
}

#[cfg(test)]
mod tests;
