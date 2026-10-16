//! Stock in the Explorer's name searches (AP-LIB-06, AP-LIB-07, AP-BRW-23, AP-BRW-26): which searches ask the stock
//! index, how a stock hit reads as a row, what the source filter counts and what the list says when it holds only a
//! page of the hits. Pure; the Explorer does the asking (`explorer`).

use ap_model::query::{QueryToken, TokenKind, group_thousands};
use ap_stock::types::kind_of_apex;
use ap_stock::{StockHit, StockQuery, StockSearchState};

/// Where a search's results come from (the control under the search box).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    All,
    Local,
    Stock,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::All, Source::Local, Source::Stock];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }

    pub fn uses_local(self) -> bool {
        self != Source::Stock
    }

    pub fn uses_stock(self) -> bool {
        self != Source::Local
    }
}

/// The stock query a search maps to: the name words and the kinds its `type:` tokens name, `pages` pages of
/// [`StockQuery::PAGE_SIZE`] rows. None when the stock library does not apply: a query that uses what only GDT assets
/// have (`gdt:`, `prop:`, `is:`), or no name word at all (AP-LIB-07).
pub fn stock_query(tokens: &[QueryToken], pages: usize) -> Option<StockQuery> {
    if tokens.iter().any(|t| {
        matches!(t.kind, TokenKind::Gdt | TokenKind::Prop | TokenKind::Modified | TokenKind::Problems | TokenKind::Changed)
    }) {
        return None;
    }
    let words: Vec<String> = tokens.iter().filter(|t| t.kind == TokenKind::Name).map(|t| t.value.clone()).collect();
    if words.is_empty() {
        return None;
    }
    let mut kinds: Vec<String> = Vec::new();
    for t in tokens.iter().filter(|t| t.kind == TokenKind::Type) {
        let kind = kind_of_apex(&t.value);
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    let mut query = StockQuery::new(words, kinds);
    query.limit = StockQuery::PAGE_SIZE * pages.max(1);
    Some(query)
}

/// The kinds the query's `type:` tokens name (the facet counts keep only these).
pub fn type_kinds(tokens: &[QueryToken]) -> Vec<String> {
    let mut kinds: Vec<String> = Vec::new();
    for t in tokens.iter().filter(|t| t.kind == TokenKind::Type) {
        let kind = kind_of_apex(&t.value);
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    kinds
}

/// The line after a stock row's name: the zone it ships in ("zm_levelcommon.ff"), "+N" for more zones, and for a few
/// kinds the kind itself.
pub fn source_line(hit: &StockHit) -> String {
    let mut zone = if hit.zone().is_empty() { "stock".to_owned() } else { format!("{}.ff", hit.zone()) };
    if hit.zones.len() > 1 {
        zone.push_str(&format!(" +{}", hit.zones.len() - 1));
    }
    match hit.kind().as_str() {
        "weapon" | "xmodel" | "xanim" | "material" | "image" => zone,
        "attachmentunique" => format!("{zone} · attachment unique"),
        "attachmentcosmeticvariant" => format!("{zone} · cosmetic variant"),
        other => format!("{zone} · {other}"),
    }
}

/// What a stock answer adds to the list.
#[derive(Debug, PartialEq, Eq)]
pub struct Merged<'a> {
    /// The hits to list, in the index's rank, minus those a local asset of the same kind and name hides.
    pub rows: Vec<&'a StockHit>,
    /// The index holds more than this page: the list ends in "Show more stock assets".
    pub more: bool,
    /// "Showing the first 200 of 1,203 stock assets." while there is more.
    pub note: String,
}

/// The rows of `state` that show: a local asset of the same kind and name wins (AP-LIB-06), compared by `has_local`.
pub fn merge<'a>(state: &'a StockSearchState, has_local: impl Fn(&StockHit) -> bool) -> Merged<'a> {
    let rows = state.result.items.iter().filter(|hit| !has_local(hit)).collect();
    let more = state.result.items.len() < state.result.total;
    let note = if more {
        format!(
            "Showing the first {} of {} stock assets.",
            group_thousands(state.result.items.len()),
            group_thousands(state.result.total)
        )
    } else {
        String::new()
    };
    Merged { rows, more, note }
}

/// "All 12" / "Local 4" / "Stock 8" (plain "Stock" while the answer is on its way).
pub fn source_labels(local: usize, stock: Option<usize>) -> [String; 3] {
    [
        format!("All {}", group_thousands(local + stock.unwrap_or(0))),
        format!("Local {}", group_thousands(local)),
        stock.map_or_else(|| "Stock".to_owned(), |n| format!("Stock {}", group_thousands(n))),
    ]
}

/// "14 of 18,402 assets": hits shown over the install's assets, the index's included once it answered.
pub fn count_line(shown: usize, local_total: usize, stock_assets: Option<usize>) -> String {
    format!("{} of {} assets", group_thousands(shown), group_thousands(local_total + stock_assets.unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use ap_model::query::parse;
    use ap_stock::{StockResult, StockSearchState};

    use super::*;

    fn hit(engine: &str, name: &str, zones: &[&str]) -> StockHit {
        StockHit { engine_type: engine.into(), name: name.into(), zones: zones.iter().map(|z| (*z).to_owned()).collect() }
    }

    #[test]
    fn ap_lib_07_stock_is_asked_for_name_words_and_types_only() {
        let q = stock_query(&parse("ar_standard type:weapon "), 1).unwrap();
        assert_eq!(q.words, ["ar_standard"]);
        assert_eq!(q.kinds, ["weapon"]);
        assert_eq!(q.limit, 200);
        assert!(stock_query(&parse("ar gdt:zm_weapons"), 1).is_none());
        assert!(stock_query(&parse("ar prop:damage>=10"), 1).is_none());
        assert!(stock_query(&parse("ar is:changed"), 1).is_none());
        assert!(stock_query(&parse("type:weapon "), 1).is_none(), "no name word, nothing to search the index by");
        assert_eq!(stock_query(&parse("ar"), 3).unwrap().limit, 600, "each Show more adds a page");
    }

    #[test]
    fn ap_lib_06_a_type_token_names_its_kind_once() {
        let q = stock_query(&parse("x type:bulletweapon type:projectileweapon type:xmodel "), 1).unwrap();
        assert_eq!(q.kinds, ["weapon", "xmodel"]);
    }

    #[test]
    fn ap_brw_26_a_stock_row_names_its_zone_and_the_rest_of_them() {
        assert_eq!(source_line(&hit("WEAPON", "a", &["zm_levelcommon"])), "zm_levelcommon.ff");
        assert_eq!(source_line(&hit("XMODEL", "a", &["core_common", "zm_a", "zm_b"])), "core_common.ff +2");
        assert_eq!(source_line(&hit("ATTACHMENT_UNIQUE", "a", &["zm_a"])), "zm_a.ff · attachment unique");
        assert_eq!(source_line(&hit("ATTACHMENT_COSMETIC_VARIANT", "a", &["zm_a"])), "zm_a.ff · cosmetic variant");
        assert_eq!(source_line(&hit("FX", "a", &["zm_a"])), "zm_a.ff · fx");
        assert_eq!(source_line(&hit("FX", "a", &[])), "stock · fx");
    }

    #[test]
    fn ap_lib_06_a_local_twin_hides_the_stock_row_and_the_note_counts_the_whole_page() {
        let state = StockSearchState {
            key: "k".into(),
            limit: 200,
            result: StockResult {
                items: vec![hit("WEAPON", "ar_a", &["z"]), hit("WEAPON", "ar_b", &["z"])],
                total: 1203,
                ..Default::default()
            },
            ..Default::default()
        };
        let merged = merge(&state, |h| h.name == "ar_a");
        assert_eq!(merged.rows.len(), 1);
        assert!(merged.more);
        assert_eq!(merged.note, "Showing the first 2 of 1,203 stock assets.");
        let all = StockSearchState { result: StockResult { items: state.result.items.clone(), total: 2, ..Default::default() }, ..Default::default() };
        let merged = merge(&all, |_| false);
        assert!(!merged.more);
        assert_eq!(merged.note, "");
    }

    #[test]
    fn ap_brw_23_the_source_filter_and_the_count_include_stock_once_it_answered() {
        assert_eq!(source_labels(4, Some(8)), ["All 12", "Local 4", "Stock 8"]);
        assert_eq!(source_labels(4, None), ["All 4", "Local 4", "Stock"]);
        assert_eq!(count_line(12, 18_402, Some(460_000)), "12 of 478,402 assets");
        assert_eq!(count_line(4, 18_402, None), "4 of 18,402 assets");
        assert_eq!(Source::from_index(Source::Stock.index()), Source::Stock);
    }
}
