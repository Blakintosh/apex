//! The palette's slow search (AP-PAL-10): a query that reads property values (`prop:`, `is:modified`) over a live
//! install of more than 5000 assets is debounced 150 ms, then scanned off the UI thread in chunks of 64 GDTs, each chunk
//! fanned out across cores; a newer keystroke cancels it between chunks and its results are dropped. Every other query
//! runs on the keystroke, as before.
//!
//! The scheduling ([`Gate`]) and the scan ([`scan`]) are pure and tested here; `palette.rs` joins them to the window.
//!
//! The Explorer's Filters box runs every search over a big install the same way ([`scan_all`]) with no wait, so the
//! list follows the typing and the UI thread never reads an asset's values for it (AP-BRW-16).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ap_model::query::{AssetView, Matcher, QueryToken, TopAssets, first_name_word, touches_properties};
use ap_model::record::RecordId;
use ap_model::store::ScanAsset;

/// How long the palette waits after the last keystroke before it scans.
pub const DEBOUNCE_MS: u64 = 150;
/// GDTs per chunk; a keystroke is noticed between chunks.
pub const CHUNK: usize = 64;
/// Over this many assets a value-reading query goes off the UI thread.
pub const ASYNC_ABOVE: usize = 5000;

/// Whether `tokens` over `assets` live assets take the slow path.
pub fn wants_async(tokens: &[QueryToken], live: bool, assets: usize) -> bool {
    live && assets > ASYNC_ABOVE && touches_properties(tokens)
}

#[derive(Default)]
struct Inner {
    generation: AtomicU64,
    last_key_ms: AtomicU64,
}

/// What a waiting scan finds when it looks again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Poll {
    /// A newer keystroke (or a cancel) came: drop this scan.
    Stale,
    /// Keep waiting this many more milliseconds: the quiet time isn't over.
    Wait(u64),
    /// Quiet for long enough: scan now.
    Run,
}

/// Which keystroke a scan answers. Cloneable, so the scanning thread can ask whether it was overtaken.
#[derive(Clone, Default)]
pub struct Gate(Arc<Inner>);

impl Gate {
    /// A keystroke at `now_ms`: the scan it asks for is the current one, and every earlier scan is stale.
    pub fn keystroke(&self, now_ms: u64) -> u64 {
        self.0.last_key_ms.store(now_ms, Ordering::SeqCst);
        self.0.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Anything that is not a slow query (another mode, the palette closing): in-flight scans are stale.
    pub fn cancel(&self) {
        self.0.generation.fetch_add(1, Ordering::SeqCst);
    }

    pub fn is_current(&self, generation: u64) -> bool {
        self.0.generation.load(Ordering::SeqCst) == generation
    }

    /// What scan `generation` should do at `now_ms`.
    pub fn poll(&self, generation: u64, now_ms: u64) -> Poll {
        if !self.is_current(generation) {
            return Poll::Stale;
        }
        let due = self.0.last_key_ms.load(Ordering::SeqCst).saturating_add(DEBOUNCE_MS);
        if now_ms >= due { Poll::Run } else { Poll::Wait(due - now_ms) }
    }
}

/// The best `limit` assets of `groups` (one group per GDT, in load order) that pass `tokens`, ranked like the Explorer's
/// search menu. `None` when `cancelled` said so between chunks.
pub fn scan<'a, A: AssetView + Sync>(
    groups: &'a [Vec<A>],
    tokens: &[QueryToken],
    limit: usize,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Option<Vec<&'a A>> {
    let mut top: TopAssets<'a, A> = TopAssets::new(first_name_word(tokens), limit);
    each_hit(groups, tokens, cancelled, &mut |asset| top.offer(asset))?;
    Some(top.into_result())
}

/// Over this many assets the Explorer's Filters box searches off the UI thread, whatever the search reads.
pub fn filter_wants_async(assets: usize) -> bool {
    assets > ASYNC_ABOVE
}

/// Every asset of `groups` that passes `tokens`, in record order (the order a pass over the store finds them in).
/// `None` when `cancelled` said so between chunks.
pub fn scan_all(groups: &[Vec<ScanAsset>], tokens: &[QueryToken], cancelled: &(dyn Fn() -> bool + Sync)) -> Option<Vec<RecordId>> {
    let mut ids = Vec::new();
    each_hit(groups, tokens, cancelled, &mut |asset: &ScanAsset| ids.push(asset.id))?;
    ids.sort_unstable();
    Some(ids)
}

/// Hands `each` every asset of `groups` that passes `tokens`, in GDT order. A search that reads property values is
/// fanned out across cores; one that reads only names, types and GDTs is quicker than starting the threads, and runs
/// as one pass. `None` when `cancelled` said so between chunks.
fn each_hit<'a, A: AssetView + Sync>(
    groups: &'a [Vec<A>],
    tokens: &[QueryToken],
    cancelled: &(dyn Fn() -> bool + Sync),
    each: &mut dyn FnMut(&'a A),
) -> Option<()> {
    let threads = if touches_properties(tokens) {
        std::thread::available_parallelism().map_or(4, std::num::NonZero::get).clamp(1, CHUNK)
    } else {
        1
    };
    let mut start = 0;
    while start < groups.len() {
        if cancelled() {
            return None;
        }
        let chunk = &groups[start..(start + CHUNK).min(groups.len())];
        let workers = threads.min(chunk.len());
        if workers <= 1 {
            let mut matcher = Matcher::new(tokens);
            chunk.iter().flatten().filter(|a| matcher.matches(*a)).for_each(&mut *each);
            start += CHUNK;
            continue;
        }
        let mut hits: Vec<(usize, Vec<&'a A>)> = std::thread::scope(|scope| {
            #[allow(clippy::needless_collect, reason = "every thread starts before any is joined; joining lazily would scan one chunk at a time")]
            let handles: Vec<_> = (0..workers)
                .map(|w| {
                    scope.spawn(move || {
                        let mut found = Vec::new();
                        // One matcher per thread: it remembers the last type and GDT it saw.
                        let mut matcher = Matcher::new(tokens);
                        for i in (w..chunk.len()).step_by(workers) {
                            found.push((i, chunk[i].iter().filter(|a| matcher.matches(*a)).collect::<Vec<&A>>()));
                        }
                        found
                    })
                })
                .collect::<Vec<_>>();
            handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        // In GDT order, so where a tie lands does not depend on which core got there first.
        hits.sort_by_key(|h| h.0);
        for (_, group) in hits {
            group.into_iter().for_each(&mut *each);
        }
        start += CHUNK;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use std::ops::ControlFlow;
    use std::sync::atomic::AtomicUsize;

    use ap_gdf::AssetSchema;
    use ap_model::query::parse;

    use super::*;

    struct Fake {
        name: String,
        damage: u32,
    }

    impl AssetView for Fake {
        fn name(&self) -> &str {
            &self.name
        }
        fn type_name(&self) -> &str {
            "weapon"
        }
        fn gdt_name(&self) -> &str {
            "source_data/w.gdt"
        }
        fn props(&self, visit: &mut dyn FnMut(&str, &str) -> ControlFlow<()>) {
            let _ = visit("damage", &self.damage.to_string());
        }
        fn changed_this_session(&self) -> bool {
            false
        }
        fn has_problems(&self) -> bool {
            false
        }
        fn schema(&self) -> Option<&AssetSchema> {
            None
        }
    }

    /// `gdts` GDTs of three assets each.
    fn corpus(gdts: usize) -> Vec<Vec<Fake>> {
        (0..gdts)
            .map(|g| (0..3).map(|i| Fake { name: format!("wpn_{g}_{i}"), damage: ((g * 3 + i) % 100) as u32 }).collect())
            .collect()
    }

    #[test]
    fn ap_pal_10_only_a_value_reading_query_over_a_big_live_install_goes_off_the_ui_thread() {
        let prop = parse("prop:damage>10");
        let name = parse("wpn_a");
        let modified = parse("is:modified");
        assert!(wants_async(&prop, true, 5001));
        assert!(wants_async(&modified, true, 122_000));
        assert!(!wants_async(&prop, true, 5000), "5000 is not over 5000");
        assert!(!wants_async(&prop, false, 122_000), "sample data never");
        assert!(!wants_async(&name, true, 122_000), "a name query is cheap");
        assert!(!wants_async(&parse("type:weapon gdt:zm"), true, 122_000));
    }

    #[test]
    fn ap_pal_10_a_keystroke_waits_150_ms_and_a_newer_one_makes_it_stale() {
        // A fake clock: the times are passed in.
        let gate = Gate::default();
        let first = gate.keystroke(0);
        assert_eq!(gate.poll(first, 100), Poll::Wait(50));
        let second = gate.keystroke(100);
        // The first scan wakes at 150: overtaken.
        assert_eq!(gate.poll(first, 150), Poll::Stale);
        // The second is not due until 250.
        assert_eq!(gate.poll(second, 150), Poll::Wait(100));
        assert_eq!(gate.poll(second, 249), Poll::Wait(1));
        assert_eq!(gate.poll(second, 250), Poll::Run);
        assert_eq!(gate.poll(second, 900), Poll::Run);
        // Leaving the slow path (another mode, the palette closing) cancels the one waiting.
        gate.cancel();
        assert_eq!(gate.poll(second, 900), Poll::Stale);
        assert!(!gate.is_current(second));
    }

    #[test]
    fn ap_pal_10_the_chunked_parallel_scan_finds_what_one_pass_would() {
        let groups = corpus(200);
        let tokens = parse("prop:damage>=90 wpn");
        let found: Vec<&str> = scan(&groups, &tokens, 12, &|| false).unwrap().iter().map(|a| a.name()).collect();
        let mut one = Matcher::new(&tokens);
        let mut top = TopAssets::new(first_name_word(&tokens), 12);
        for a in groups.iter().flatten() {
            if one.matches(a) {
                top.offer(a);
            }
        }
        let expected: Vec<&str> = top.into_result().iter().map(|a| a.name()).collect();
        assert_eq!(found.len(), 12);
        assert_eq!(found, expected);
    }

    #[test]
    fn ap_brw_16_a_search_of_names_alone_runs_as_one_pass_and_finds_the_same() {
        let groups = corpus(200);
        for (query, count) in [("wpn_1", Some(333)), ("prop:damage>=50", None)] {
            let tokens = parse(query);
            let mut found = Vec::new();
            each_hit(&groups, &tokens, &|| false, &mut |a: &Fake| found.push(a.name())).unwrap();
            let mut one = Matcher::new(&tokens);
            let expected: Vec<&str> = groups.iter().flatten().filter(|a| one.matches(*a)).map(|a| a.name()).collect();
            assert_eq!(found, expected, "{query}: in GDT order, whether or not cores share the work");
            if let Some(count) = count {
                assert_eq!(found.len(), count, "wpn_1_*, wpn_10_* to wpn_19_* and wpn_100_* to wpn_199_*");
            }
        }
        assert!(filter_wants_async(5001) && !filter_wants_async(5000));
    }

    #[test]
    fn ap_pal_10_a_cancel_is_noticed_between_chunks_and_nothing_is_returned() {
        let groups = corpus(200); // 4 chunks of up to 64 GDTs
        let asked = AtomicUsize::new(0);
        let cancelled = || asked.fetch_add(1, Ordering::SeqCst) >= 1;
        assert!(scan(&groups, &parse("prop:damage>1"), 12, &cancelled).is_none());
        // Asked before the first chunk (no) and before the second (yes): the second chunk never ran.
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        // Never cancelled: asked once per chunk.
        let asked = AtomicUsize::new(0);
        let count = || {
            asked.fetch_add(1, Ordering::SeqCst);
            false
        };
        assert!(scan(&groups, &parse("prop:damage>1"), 12, &count).is_some());
        assert_eq!(asked.load(Ordering::SeqCst), 200_usize.div_ceil(CHUNK));
    }
}
