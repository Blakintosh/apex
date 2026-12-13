//! The Explorer's stock side (AP-LIB-04..07, AP-BRW-23, AP-BRW-26): the state a name search keeps about the stock
//! index, the background ask, and what is drawn under the search box: the source filter (All, Local, Stock), the
//! helper-missing, needs-index and indexing cards, the index's note and "Show more stock assets".
//!
//! The Explorer owns an [`ExplorerStock`] and calls in from its rebuild; everything about stock rows (their ranking,
//! their zone lines, the local twin that hides one) is `search`'s.

use ap_model::query::QueryToken;
use ap_stock::types::kind_of_apex;
use ap_stock::{StockHit, StockQuery, StockSearchState, StockState};
use titanium::prelude::*;

use super::search::{self, Source};
use super::{Changed, HELPER_OFFER, Job, Stock, spawn_call};
use crate::explorer::Explorer;

/// What the Explorer keeps of the stock library between rebuilds.
#[derive(Default)]
pub struct ExplorerStock {
    pub stock: Option<Entity<Stock>>,
    pub source: Source,
    /// Pages of stock rows asked for: Show more adds one.
    pub pages: usize,
    /// The last answer, and for which search.
    pub state: Option<StockSearchState>,
    /// The key of the search the list wants an answer for.
    pub wanted: String,
    pub job: Option<Job>,
    /// More stock hits exist than the page listed.
    pub more: bool,
    /// The list is a name search's flat results (the "overrides stock" tag shows only there).
    pub flat: bool,
    /// How many local assets the search matches, whatever the source filter lists.
    pub local_hits: usize,
    searchable: bool,
    _follow: Option<Subscription>,
}

/// A search that needs the index asked.
pub struct StockNeed {
    pub query: StockQuery,
    /// Every (kind, name) of the local rows the search shows: the ones with a stock twin get the "overrides stock" tag.
    pub locals: Vec<(String, String)>,
    pub type_kinds: Vec<String>,
}

impl ExplorerStock {
    pub fn pages(&self) -> usize {
        self.pages.max(1)
    }

    /// Show more asked for another page; a new search goes back to the first.
    pub fn start_over(&mut self) {
        self.pages = 1;
    }

    /// The stock query for these tokens when the library can answer it.
    pub fn query_for(&self, tokens: &[QueryToken], cx: &App) -> Option<StockQuery> {
        let stock = self.stock.as_ref()?.read(cx);
        if !stock.searchable() {
            return None;
        }
        search::stock_query(tokens, self.pages())
    }

    /// The answer standing for `query`, when it is the search's own at this page size.
    pub fn answer(&mut self, query: &StockQuery) -> Option<&StockSearchState> {
        self.wanted = query.key();
        self.state.as_ref().filter(|have| have.key == self.wanted && have.limit >= query.limit)
    }

    /// Whether a local asset of the hit's kind and name hides it (the local one wins).
    pub fn overridden(&self, kind: &str, name: &str) -> bool {
        self.state.as_ref().is_some_and(|s| s.overrides.contains(kind, name))
    }

    /// Whether the row for a local asset gets the "overrides stock" tag.
    pub fn local_overrides_stock(&self, type_name: &str, name: &str) -> bool {
        self.flat && self.overridden(&kind_of_apex(type_name), name)
    }
}

/// Follows the library: the cards and the rows change with its state.
pub fn attach(explorer: &mut Explorer, stock: Entity<Stock>, cx: &mut Context<Explorer>) {
    explorer.stock.searchable = stock.read(cx).searchable();
    explorer.stock._follow = Some(cx.subscribe(&stock, |this: &mut Explorer, stock, _: &Changed, cx| {
        let searchable = stock.read(cx).searchable();
        if searchable != this.stock.searchable {
            // The index appeared (or went): what was answered no longer stands.
            this.stock.searchable = searchable;
            this.stock.state = None;
        }
        this.refresh(cx);
    }));
    explorer.stock.stock = Some(stock);
    explorer.refresh(cx);
}

/// Asks the index off the UI thread. When the answer lands (and is still the one wanted) the list is built again from
/// it, so the local rows are never searched twice for one answer.
pub fn request(explorer: &mut Explorer, need: StockNeed, cx: &mut Context<Explorer>) {
    let Some(stock) = explorer.stock.stock.clone() else { return };
    let Some(db) = stock.read(cx).library.db() else { return };
    let key = need.query.key();
    let limit = need.query.limit;
    explorer.stock.job = Some(spawn_call(
        cx,
        move |cancel| db.search_with_locals(&need.query, &need.locals, &need.type_kinds, cancel).ok(),
        move |this: &mut Explorer, answer: Option<StockSearchState>, cx| {
            if this.stock.wanted != key {
                return;
            }
            if let Some(mut state) = answer {
                state.limit = limit;
                this.stock.state = Some(state);
                this.refresh(cx);
            }
        },
    ));
}

/// Show more stock assets.
pub fn show_more(explorer: &mut Explorer, cx: &mut Context<Explorer>) {
    explorer.stock.pages = explorer.stock.pages() + 1;
    explorer.refresh(cx);
}

/// A new search starts the stock paging over (0.4.4 kept the enlarged page for the next search: `ap_lib_fix_a_new_search_starts_the_stock_pages_over`).
pub fn reset_pages(explorer: &mut Explorer) {
    explorer.stock.start_over();
}

/// Where a name is searched, for the Filters box: the install's assets, the stock library's, or both. `None` while
/// no name is searched or the library can't be.
pub fn source_filter(explorer: &Entity<Explorer>, cx: &App) -> Option<AnyElement> {
    let ex = explorer.read(cx);
    let stock = ex.stock.stock.clone()?;
    if !ex.has_name_word() || !stock.read(cx).searchable() {
        return None;
    }
    let sum = ex.stock.state.as_ref().filter(|s| s.key == ex.stock.wanted).map(|s| s.result.kind_counts.values().sum::<usize>());
    let labels = search::source_labels(ex.stock.local_hits, sum).into_iter().map(SharedString::from).collect();
    let target = explorer.clone();
    Some(
        Segmented::new("explorer-source", "Search in", labels, ex.stock.source.index())
            .compact()
            .on_pick(move |i, _, cx| {
                target.update(cx, |e, cx| {
                    e.stock.source = Source::from_index(i);
                    e.refresh(cx);
                });
            })
            .into_any_element(),
    )
}

/// What stock adds over the list while a name is searched: one card per library state, the note and Show more.
#[allow(clippy::too_many_lines, reason = "one card per library state, the note and Show more")]
pub fn cards(explorer: &Entity<Explorer>, cx: &App) -> Vec<AnyElement> {
    let ex = explorer.read(cx);
    let Some(stock_entity) = ex.stock.stock.clone() else { return Vec::new() };
    if !ex.has_name_word() {
        return Vec::new();
    }
    let stock = stock_entity.read(cx);
    let mut out: Vec<AnyElement> = Vec::new();
    let not_now = |id: &'static str, entity: &Entity<Stock>, index: bool| {
        let entity = entity.clone();
        Button::new(id, "Not now").kind(ButtonKind::Ghost).size(ControlSize::Compact).on_click(move |_, _, cx| {
            entity.update(cx, |s, cx| {
                if index {
                    s.index_offer_dismissed = true;
                } else {
                    s.offer_dismissed = true;
                }
                cx.emit(Changed);
                cx.notify();
            });
        })
    };
    match stock.state() {
        StockState::HelperMissing if !stock.offer_dismissed => out.push(card(
            "stock-offer",
            None,
            HELPER_OFFER.to_owned(),
            None,
            vec![
                Button::new("stock-offer-install", "Install")
                    .kind(ButtonKind::Primary)
                    .size(ControlSize::Compact)
                    .on_click(|_, window, cx| super::helper_panel::open(window, cx)),
                not_now("stock-offer-not-now", &stock_entity, false),
            ],
        )),
        StockState::NeedsIndex if !stock.index_offer_dismissed => {
            let entity = stock_entity.clone();
            out.push(card(
                "stock-index-offer",
                Some(INDEX_OFFER_TITLE),
                index_offer(&stock.library.problem()),
                None,
                vec![
                    Button::new("stock-index-build", "Build index now")
                        .kind(ButtonKind::Primary)
                        .size(ControlSize::Compact)
                        .on_click(move |_, _, cx| entity.update(cx, |s, cx| s.build_index(cx))),
                    not_now("stock-index-not-now", &stock_entity, true),
                ],
            ));
        }
        StockState::Indexing => {
            let progress = stock.library.progress();
            let text = if progress.is_empty() { "Indexing stock assets…".to_owned() } else { progress };
            let fraction = stock.library.progress_fraction();
            let entity = stock_entity.clone();
            out.push(card(
                "stock-index-progress",
                None,
                text,
                Some((fraction > 0.0).then_some(fraction as f32)),
                vec![
                    Button::new("stock-index-cancel", "Cancel")
                        .kind(ButtonKind::Ghost)
                        .size(ControlSize::Compact)
                        .on_click(move |_, _, cx| entity.update(cx, |s, _| s.cancel_index())),
                ],
            ));
        }
        _ => {}
    }
    let note = stock_note(stock);
    if !note.is_empty() {
        out.push(text(Text::Caption, note).fg(Fg::Subtle).into_any_element());
    }
    if ex.stock.more && ex.stock.source.uses_stock() {
        let target = explorer.clone();
        out.push(
            Button::new("stock-more", "Show more stock assets")
                .kind(ButtonKind::Ghost)
                .size(ControlSize::Compact)
                .on_click(move |_, _, cx| target.update(cx, show_more))
                .into_any_element(),
        );
    }
    out
}

/// Why the library has nothing to search yet or failed, in a line under the results; empty when all is well.
pub fn stock_note(stock: &Stock) -> String {
    let problem = stock.library.problem();
    match stock.state() {
        StockState::Indexing if stock.library.exe_path().is_some() => {
            "Stock assets are being indexed. They appear here when it is done.".to_owned()
        }
        StockState::NeedsIndex if !problem.is_empty() => format!("The stock index can't be used: {problem}"),
        StockState::Failed if !problem.is_empty() => format!("The stock library couldn't start: {problem}"),
        _ => String::new(),
    }
}

/// A calm card under the search: a sentence, an optional progress line, and its actions.
fn card(
    id: &'static str,
    title: Option<&'static str>,
    message: String,
    progress: Option<Option<f32>>,
    actions: Vec<Button>,
) -> AnyElement {
    panel(Surface::Sunken)
        .border(Border::Default)
        .radius(Radius::Sm)
        .pad(Space::S3)
        .gap(Space::S2)
        .id(id)
        .children(title.map(|t| text(Text::Body, t)))
        .child(text(Text::Caption, message).fg(Fg::Muted))
        .children(progress.map(ProgressLine::new))
        .child(hstack().gap(Space::S2).children(actions))
        .into_any_element()
}

/// The needs-index card's title (AP-LIB-05).
pub const INDEX_OFFER_TITLE: &str = "Stock library needs a one-time index";

/// The needs-index card's words: what the library said was wrong (if anything), then what the index costs.
pub fn index_offer(problem: &str) -> String {
    let lead = if problem.is_empty() { String::new() } else { format!("{problem} ") };
    format!(
        "{lead}Searching the game's own assets needs a one-time index of them: about 1-3 minutes and a fair amount of memory while it runs. It can be cancelled and picks up where it stopped. Your own assets are searchable meanwhile."
    )
}

/// The local rows' (kind, name) the stock index is asked about, from a hit list.
pub fn locals_of<'a>(rows: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<(String, String)> {
    rows.into_iter().map(|(ty, name)| (kind_of_apex(ty), name.to_owned())).collect()
}

/// A stock hit's row key: stable across rebuilds, apart from every asset row's `r<index>`.
pub fn row_key(hit: &StockHit) -> String {
    format!("s:{}:{}", hit.engine_type, hit.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_lib_05_the_index_card_has_its_title_and_says_what_the_index_costs() {
        assert_eq!(INDEX_OFFER_TITLE, "Stock library needs a one-time index");
        let plain = index_offer("");
        assert!(plain.starts_with("Searching the game's own assets needs a one-time index"), "{plain}");
        assert!(plain.contains("1-3 minutes") && plain.contains("picks up where it stopped"));
        assert!(index_offer("The index is out of date.").starts_with("The index is out of date. Searching"));
        assert!(HELPER_OFFER.starts_with("Stock library needs the BO3 Mod Tools stock helper"));
    }

    #[test]
    fn ap_lib_fix_a_new_search_starts_the_stock_pages_over() {
        let mut stock = ExplorerStock::default();
        assert_eq!(stock.pages(), 1);
        stock.pages = stock.pages() + 1;
        stock.pages = stock.pages() + 1;
        assert_eq!(stock.pages(), 3, "Show more twice asks for three pages");
        stock.start_over();
        assert_eq!(stock.pages(), 1, "0.4.4 kept asking for 600 rows for the next search too");
    }

    #[test]
    fn ap_brw_26_a_local_row_is_tagged_only_in_a_flat_list_with_a_stock_twin() {
        use ap_stock::{LocalOverrides, StockSearchState};
        let mut stock = ExplorerStock::default();
        assert!(!stock.local_overrides_stock("bulletweapon", "ar_standard_zm"));
        stock.state = Some(StockSearchState { ..StockSearchState::default() });
        stock.flat = true;
        assert!(!stock.local_overrides_stock("bulletweapon", "ar_standard_zm"), "no twin in the answer");
        let _ = LocalOverrides::default();
    }
}
