//! The open asset with no row in the list (AP-BRW-10): a closed group or a filter hides it. A compact line over the
//! tree says which, names the asset with its GDT (two assets can share a name), and shows it in one click without a
//! dialog. Showing it keeps what it changed: the filters, the open groups, the type facet and the row at the top come
//! back with Back, until the filters are changed by hand.

use std::collections::HashSet;

use ap_model::query::{self, Matcher, QueryToken};
use ap_model::record::RecordId;
use titanium::prelude::*;

use super::rows::Row;
use super::{Explorer, Grouping, filters};
use crate::document::Document;

/// Why the open asset has no row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hidden {
    /// Its group (or the asset it derives from) is folded shut.
    Collapsed,
    /// The filters (or the type facet over a name search) leave it out.
    Filtered,
}

/// A row the list can be scrolled back to, by what it shows rather than where it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RowKey {
    Asset(RecordId),
    Group(String),
}

/// The list as it was before Show: what Back puts back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Before {
    fields: filters::Fields,
    rows_on: [bool; 4],
    expanded: HashSet<String>,
    auto: HashSet<String>,
    folded: HashSet<RecordId>,
    facet: Option<String>,
    grouping: Grouping,
    top: Option<RowKey>,
}

/// The cached answer to "is the open asset hidden", good while the rows and the open asset stay as they were.
pub(super) type HiddenMemo = Option<(Option<RecordId>, u64, Option<(RecordId, Hidden)>)>;

/// Why `id` has no row in `rows`; `None` when it has one, or isn't an asset the tree could list (gone, shipped).
pub(super) fn hidden_reason(
    doc: &Document,
    rows: &[Row],
    tokens: &[QueryToken],
    facet: Option<&str>,
    id: RecordId,
) -> Option<Hidden> {
    let rec = doc.store.record(id);
    if !rec.is_live() || rec.is_stock() || doc.store.is_stock(id) {
        return None;
    }
    if rows.iter().any(|r| matches!(r, Row::Asset { id: i, pinned_entry: false, .. } if *i == id)) {
        return None;
    }
    let filtered = !tokens.is_empty()
        && (!Matcher::new(tokens).matches(&doc.view(id))
            || facet.is_some_and(|f| !rec.type_name().eq_ignore_ascii_case(f)));
    Some(if filtered { Hidden::Filtered } else { Hidden::Collapsed })
}

/// The line over the tree: "wpn_ar · zm_weapons is hidden by the filters".
pub fn hidden_line(name: &str, gdt: &str, why: Hidden) -> String {
    match why {
        Hidden::Collapsed => format!("{name} · {gdt} is in a collapsed group"),
        Hidden::Filtered => format!("{name} · {gdt} is hidden by the filters"),
    }
}

/// The Show button's tooltip: what it changes, and that Back undoes it.
pub fn show_tip(why: Hidden) -> &'static str {
    match why {
        Hidden::Collapsed => "Open its groups and select it. Back closes them again.",
        Hidden::Filtered => "Clear the filters and select it. Back puts the filters back.",
    }
}

/// The line while Back is offered and nothing is hidden.
pub fn shown_line(name: &str, gdt: &str) -> String {
    format!("Showing {name} · {gdt}")
}

pub const BACK_TIP: &str = "Back to the filters, open groups and scroll you had before";

/// What a row shows, as a key that survives a rebuild.
pub(super) fn key_at(rows: &[Row], index: usize) -> Option<RowKey> {
    match rows.get(index)? {
        Row::Asset { id, pinned_entry: false, .. } => Some(RowKey::Asset(*id)),
        Row::Group { key, .. } => Some(RowKey::Group(key.clone())),
        _ => None,
    }
}

/// Where `key` is in `rows` now.
pub(super) fn index_of(rows: &[Row], key: &RowKey) -> Option<usize> {
    rows.iter().position(|r| match (r, key) {
        (Row::Asset { id, pinned_entry: false, .. }, RowKey::Asset(want)) => id == want,
        (Row::Group { key, .. }, RowKey::Group(want)) => key == want,
        _ => false,
    })
}

impl Explorer {
    /// The open asset and why it has no row, when it has none (asked as the pane draws, so it is cached).
    pub fn hidden_active(&self, cx: &App) -> Option<(RecordId, Hidden)> {
        let active = self.active.get();
        if let Some((was, generation, answer)) = self.hidden_memo.get()
            && was == active
            && generation == self.rows_gen
        {
            return answer;
        }
        let answer = self.find_hidden(active, cx);
        self.hidden_memo.set(Some((active, self.rows_gen, answer)));
        answer
    }

    fn find_hidden(&self, active: Option<RecordId>, cx: &App) -> Option<(RecordId, Hidden)> {
        let id = active?;
        // A search still running on another thread: the rows on screen are about to change.
        if self.scan.is_some() || self.loading {
            return None;
        }
        let doc = self.document.as_ref()?.read(cx);
        hidden_reason(doc, &self.rows, &self.tokens(), self.facet.as_deref(), id).map(|why| (id, why))
    }

    /// Whether Back is offered.
    pub fn can_go_back(&self) -> bool {
        self.back.is_some()
    }

    /// The asset's name and its GDT's short name, for the line over the tree.
    pub fn name_and_gdt(&self, id: RecordId, cx: &App) -> Option<(String, String)> {
        let store = &self.document.as_ref()?.read(cx).store;
        let rec = store.record(id);
        Some((rec.name().to_owned(), query::short_gdt(store.gdt(rec.gdt()).name()).to_owned()))
    }

    fn before(&self, top: usize, cx: &App) -> Before {
        Before {
            fields: self.fields(cx),
            rows_on: self.rows_on,
            expanded: self.expanded.clone(),
            auto: self.auto.clone(),
            folded: self.folded.clone(),
            facet: self.facet.clone(),
            grouping: self.grouping,
            top: key_at(&self.rows, top),
        }
    }

    /// Show: `id`'s groups open (and the assets it derives from unfold), its row selected; a filter that hides it is
    /// cleared. The list as it was is kept for Back. `top` is the row at the top of the list now. Returns the row to
    /// scroll to.
    pub fn show_hidden(&mut self, id: RecordId, top: usize, window: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        let before = self.back.take().unwrap_or_else(|| self.before(top, cx));
        self.unfold_ancestors(id, cx);
        let (row, _) = self.reveal(id, window, cx);
        // After the reveal: clearing the filters drops any Back, as a change by hand does.
        self.back = Some(before);
        cx.notify();
        row
    }

    /// Back: the filters, open groups, facet and top row from before Show. Returns the row to put at the top.
    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        let before = self.back.take()?;
        for row in filters::Row::ALL {
            let value = match row {
                filters::Row::Name => before.fields.name.clone(),
                filters::Row::Types => before.fields.types.clone(),
                filters::Row::Gdts => before.fields.gdts.clone(),
                filters::Row::Values => before.fields.values.clone(),
            };
            self.row_input(row).clone().update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.rows_on = before.rows_on;
        self.only = before.fields.only;
        self.save_filters(cx);
        self.sync_query(cx);
        if self.grouping != before.grouping {
            self.grouping = before.grouping;
            self.selected_group = None;
        }
        self.expanded = before.expanded;
        self.auto = before.auto;
        self.folded = before.folded;
        self.facet = before.facet;
        crate::stock::explorer::reset_pages(self);
        // The rows are built here and now, not on another thread, so the top row can be found in them.
        self.drop_scan();
        self.built = None;
        self.rebuild(cx);
        before.top.and_then(|key| index_of(&self.rows, &key))
    }

    /// The assets `id` derives from unfold, so its row is listed under them.
    fn unfold_ancestors(&mut self, id: RecordId, cx: &App) {
        let Some(doc) = self.document.as_ref().map(|d| d.read(cx)) else { return };
        let store = &doc.store;
        let mut parent = store.record(id).parent().map(str::to_owned);
        let mut seen = 0;
        while let Some(name) = parent.take() {
            seen += 1;
            if seen > 64 {
                break;
            }
            let ids = store.all_named(&name);
            self.folded.retain(|f| !ids.contains(f));
            parent = ids.first().and_then(|&p| store.record(p).parent()).map(str::to_owned);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "tests")]

    use std::collections::HashSet;

    use super::*;
    use crate::explorer::rows::{self, Tree, View};
    use crate::test_assets::{id, root, store};

    fn doc() -> Document {
        Document::new(store(&[root("gun", "bulletweapon", &[]), root("smoke", "fx", &[])], &[]))
    }

    fn build(doc: &Document, expanded: &HashSet<String>, hits: Option<&HashSet<RecordId>>) -> Vec<Row> {
        let folded = HashSet::new();
        let tree = Tree { doc, hits, grouping: Grouping::Gdt, expanded, folded: &folded, auto_limit: 0, view: View::default() };
        rows::build(&tree, &mut HashSet::new())
    }

    fn open_all(doc: &Document) -> HashSet<String> {
        let gdt = doc.store.gdt(doc.store.record(id(&doc.store, "gun")).gdt()).name().to_owned();
        [rows::gdt_key(&gdt), format!("t:{gdt}:bulletweapon"), format!("t:{gdt}:fx")].into_iter().collect()
    }

    #[test]
    fn ap_brw_10_a_closed_group_hides_the_open_asset_and_an_open_one_lists_it() {
        let d = doc();
        let gun = id(&d.store, "gun");
        let shut = build(&d, &HashSet::new(), None);
        assert_eq!(hidden_reason(&d, &shut, &[], None, gun), Some(Hidden::Collapsed));
        let open = build(&d, &open_all(&d), None);
        assert_eq!(hidden_reason(&d, &open, &[], None, gun), None, "listed: nothing to offer");
    }

    #[test]
    fn ap_brw_10_a_filter_that_leaves_the_open_asset_out_is_named_as_the_reason() {
        let d = doc();
        let (gun, smoke) = (id(&d.store, "gun"), id(&d.store, "smoke"));
        let tokens = query::parse("type:fx");
        let hits: HashSet<RecordId> = [smoke].into_iter().collect();
        let rows = build(&d, &open_all(&d), Some(&hits));
        assert_eq!(hidden_reason(&d, &rows, &tokens, None, gun), Some(Hidden::Filtered));
        // It matches the name, but the type facet picked leaves it out.
        let named = query::parse("u");
        assert_eq!(hidden_reason(&d, &[], &named, Some("fx"), gun), Some(Hidden::Filtered));
        // It matches and only its group is shut.
        assert_eq!(hidden_reason(&d, &[], &named, None, gun), Some(Hidden::Collapsed));
    }

    #[test]
    fn ap_brw_10_the_line_names_the_gdt_so_two_assets_of_one_name_read_apart() {
        assert_eq!(hidden_line("wpn_ar", "zm_weapons", Hidden::Filtered), "wpn_ar · zm_weapons is hidden by the filters");
        assert_eq!(hidden_line("wpn_ar", "mp_weapons", Hidden::Collapsed), "wpn_ar · mp_weapons is in a collapsed group");
        assert_eq!(shown_line("wpn_ar", "zm_weapons"), "Showing wpn_ar · zm_weapons");
        assert!(show_tip(Hidden::Filtered).contains("Back"));
        assert!(show_tip(Hidden::Collapsed).contains("Back"));
    }

    #[test]
    fn ap_brw_10_back_finds_its_top_row_by_what_it_showed_after_a_rebuild() {
        let d = doc();
        let gun = id(&d.store, "gun");
        let open = build(&d, &open_all(&d), None);
        let at = open.iter().position(|r| matches!(r, Row::Asset { id, .. } if *id == gun)).unwrap();
        let key = key_at(&open, at).unwrap();
        assert_eq!(key, RowKey::Asset(gun));
        assert_eq!(index_of(&open, &key), Some(at));
        // The group at the top is found by its key too; a row that is gone is not found.
        let group = key_at(&open, 0).unwrap();
        assert!(matches!(group, RowKey::Group(_)));
        let shut = build(&d, &HashSet::new(), None);
        assert_eq!(index_of(&shut, &group), Some(0));
        assert_eq!(index_of(&shut, &key), None);
    }
}
