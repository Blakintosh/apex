//! The Stock sounds window's words and numbers (AP-SND-15..24, C# `StockSoundsViewModel`): row columns, the count line,
//! the details pane's fields, how a length and a size read, why a list is empty, and why Create local copy is off.
//! Pure.

use ap_model::query::group_thousands;
use ap_stock::{StockError, StockSoundDef, StockSoundItem};

/// Rows asked of the helper in one request.
pub const PAGE_SIZE: usize = 200;
/// Rows a page of the list adds: the helper is asked again until that many pass the filters, or there are no more.
pub const PAGE_GOAL: usize = 120;

/// "1.25 s" under ten seconds, "42 s" under a minute, then "m:ss".
pub fn duration(ms: i32) -> String {
    if ms < 10_000 {
        let seconds = f64::from(ms) / 1000.0;
        // "0.0#": one decimal, a second only when it isn't zero.
        let two = format!("{seconds:.2}");
        let text = if two.ends_with('0') { format!("{seconds:.1}") } else { two };
        return format!("{text} s");
    }
    let s = (f64::from(ms) / 1000.0).round() as i64;
    if s < 60 { format!("{s} s") } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// "812 B", "3.4 KB", "1.2 MB".
pub fn bytes(n: i64) -> String {
    let trim = |v: f64| {
        let text = format!("{v:.1}");
        text.strip_suffix(".0").map_or(text.clone(), str::to_owned)
    };
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{} KB", trim(n as f64 / 1024.0))
    } else {
        format!("{} MB", trim(n as f64 / 1_048_576.0))
    }
}

/// "zm_castle", or "core_ui +1" when several zones define it.
pub fn zone_text(item: &StockSoundItem) -> String {
    match item.zones.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [first, rest @ ..] => format!("{first} +{}", rest.len()),
    }
}

pub fn lang_text(item: &StockSoundItem) -> &str {
    if item.lang == "all" { "" } else { &item.lang }
}

pub fn variants_text(item: &StockSoundItem) -> String {
    if item.variants > 0 { group_thousands(item.variants as usize) } else { String::new() }
}

pub fn storage_text(item: &StockSoundItem) -> &str {
    if item.storage == "unknown" { "" } else { &item.storage }
}

pub fn length_text(item: &StockSoundItem) -> String {
    if item.has_audio { duration(item.duration_ms) } else { "no audio".to_owned() }
}

/// Primed sounds stream (a preloaded start and a stream); unknown ones load.
pub fn storage_class(storage: &str) -> &'static str {
    if matches!(storage, "streamed" | "primed") { "streamed" } else { "loaded" }
}

/// What the filters ask: Any, Loaded or Streamed (applied on the client).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Storage {
    #[default]
    Any,
    Loaded,
    Streamed,
}

impl Storage {
    pub const ALL: [Storage; 3] = [Storage::Any, Storage::Loaded, Storage::Streamed];

    pub fn label(self) -> &'static str {
        match self {
            Storage::Any => "Any storage",
            Storage::Loaded => "Loaded",
            Storage::Streamed => "Streamed",
        }
    }

    pub fn wanted(self) -> Option<&'static str> {
        match self {
            Storage::Any => None,
            Storage::Loaded => Some("loaded"),
            Storage::Streamed => Some("streamed"),
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

/// The count line: "N sound(s)" or "N of M sounds" ("definition(s)" with Each zone); with a Storage filter "N loaded so
/// far, of M" until the helper runs out.
pub fn count_text(shown: usize, total: usize, every_definition: bool, storage: Storage, exhausted: bool) -> String {
    let noun = if every_definition { "definition" } else { "sound" };
    let s = |n: usize| if n == 1 { "" } else { "s" };
    if storage != Storage::Any {
        return if exhausted {
            format!("{} {noun}{}", group_thousands(shown), s(shown))
        } else {
            format!("{} {} so far, of {}", group_thousands(shown), storage.label().to_lowercase(), group_thousands(total))
        };
    }
    if shown >= total {
        format!("{} {noun}{}", group_thousands(total), s(total))
    } else {
        format!("{} of {} {noun}s", group_thousands(shown), group_thousands(total))
    }
}

/// What an empty, finished list says.
pub fn empty_note(has_filters: bool) -> &'static str {
    if has_filters { "No sound matches. Clear the filters to see them all." } else { "The index has no sound aliases." }
}

/// The note when there is no helper to ask.
pub const NO_HELPER: &str = "The stock helper (stocklib.exe) isn't installed. Install it from Components to browse the game's sounds.";

/// The helper's words for a failure, or ours for the two a user can fix.
pub fn friendly(error: &StockError) -> String {
    if error.is_unknown_method() {
        return "This stocklib.exe is older than Apex and can't list sounds. Update it from Components.".to_owned();
    }
    let text = error.to_string();
    let lower = text.to_lowercase();
    if lower.contains("index") && lower.contains("again") {
        return "The index was made before sounds were added. Build the index again from Components.".to_owned();
    }
    text
}

fn channels_text(channels: i32) -> String {
    match channels {
        1 => "mono".to_owned(),
        2 => "stereo".to_owned(),
        n => format!("{n} channels"),
    }
}

/// "1.2 s · stereo · 48 kHz · flac · 12 KB".
pub fn audio_text(d: &StockSoundDef) -> String {
    let khz = f64::from(d.rate) / 1000.0;
    let khz = {
        let text = format!("{khz:.1}");
        text.strip_suffix(".0").map_or(text.clone(), str::to_owned)
    };
    format!("{} · {} · {khz} kHz · {} · {}", duration(d.duration_ms), channels_text(d.channels), d.format, bytes(d.size))
}

fn status_text(status: &str) -> String {
    match status {
        "no_file" => "none: it plays no file".to_owned(),
        "no_audio" => "not found in any bank".to_owned(),
        "unreadable" => "the bank is stored in a form the reader can't open".to_owned(),
        "" => "unknown".to_owned(),
        other => other.to_owned(),
    }
}

/// The definition as the bank states it, read-only: label and value, in the order the pane lists them.
pub fn fields_of(d: &StockSoundDef) -> Vec<(&'static str, String)> {
    let yes = |b: bool| if b { "yes" } else { "no" }.to_owned();
    let mut out = vec![
        ("Alias", d.name.clone()),
        ("Name hash", d.hash.clone()),
        ("Zone", d.zone.clone()),
        ("Bank", d.bank.clone()),
        ("Language", if d.lang == "all" { "neutral (all)".to_owned() } else { d.lang.clone() }),
        ("Storage", d.storage.clone()),
        ("Looping", yes(d.looping)),
        ("Variants", group_thousands(d.variants.max(0) as usize)),
        ("First file", if d.file.is_empty() { "none".to_owned() } else { d.file.clone() }),
        ("Audio", if d.has_audio() { audio_text(d) } else { status_text(&d.status) }),
    ];
    if d.has_audio() {
        out.push(("In bank file", d.bank_file.clone()));
    }
    out.push(("Secondary alias", yes(d.secondary)));
    out.push(("Stop alias", yes(d.stop)));
    out.push(("Duck", yes(d.duck)));
    out.push(("Facial animation", yes(d.facial)));
    out
}

/// The definitions the details pane lists for a row: those in the row's language (else all), with the row's zone first
/// under Each zone. The one selected first is the first with audio (under Each zone, the row's own).
pub fn definitions_for(defs: &[StockSoundDef], item: &StockSoundItem, every_definition: bool) -> (Vec<StockSoundDef>, Option<usize>) {
    let mut mine: Vec<StockSoundDef> = defs.iter().filter(|d| d.lang == item.lang).cloned().collect();
    if mine.is_empty() {
        mine = defs.to_vec();
    }
    if every_definition && !item.zone().is_empty() {
        mine.sort_by_key(|d| u8::from(!d.zone.eq_ignore_ascii_case(item.zone())));
    }
    let at = if every_definition { Some(0) } else { mine.iter().position(StockSoundDef::has_audio).or(Some(0)) };
    (mine.clone(), at.filter(|_| !mine.is_empty()))
}

/// Why Create local copy is off, or what it does (also the tooltip). Empty with no definition picked.
pub fn copy_tip(def: Option<&StockSoundDef>) -> &'static str {
    match def {
        None => "",
        Some(d) if !d.has_audio() => "This sound's audio was not found, so there is nothing to copy.",
        Some(d) if d.lang != "all" => "Localized sounds can't be copied yet: their files belong under soundloc_assets.",
        Some(_) => "Copy the audio into sound_assets and add the alias to a soundalias CSV.",
    }
}

pub fn can_copy(def: Option<&StockSoundDef>) -> bool {
    def.is_some_and(|d| d.has_audio() && d.lang == "all")
}

/// "Variant 3 of 8"; empty when the sound has one.
pub fn variant_text(def: &StockSoundDef, index: usize) -> String {
    if def.variants > 1 { format!("Variant {} of {}", index + 1, def.variants) } else { String::new() }
}

/// ‹ › step through the variants, wrapping.
pub fn step_variant(index: usize, variants: i32, forward: bool) -> usize {
    let n = variants.max(1) as usize;
    if forward { (index + 1) % n } else { (index + n - 1) % n }
}

/// How long a played sound is waited for: its length (at most the output's 20 s) and 200 ms, at least 300 ms.
pub fn play_wait_ms(duration_ms: i32) -> u64 {
    let capped = u64::try_from(duration_ms.max(0)).unwrap_or(0).min(u64::from(ap_stock::StockSoundPreview::MAX_SECONDS) * 1000);
    (capped + 200).max(300)
}

/// "Playing 1.2 s", with " (it loops in the game)" for a loop.
pub fn playing_text(def: &StockSoundDef) -> String {
    let ms = def.duration_ms.min(i32::try_from(ap_stock::StockSoundPreview::MAX_SECONDS * 1000).unwrap_or(i32::MAX));
    if def.looping { format!("Playing {} (it loops in the game)", duration(ms)) } else { format!("Playing {}", duration(ms)) }
}

/// The search box waits this long after the last keystroke before it asks (every other filter asks at once).
pub const SEARCH_DEBOUNCE_MS: u64 = 180;

/// Whether the search box's text is a new question: trimmed text the last query did not use.
pub fn query_changed(applied: &str, now: &str) -> bool {
    applied.trim() != now.trim()
}

/// Whether the client-side Storage filter keeps a row.
pub fn keeps(storage: Storage, item: &StockSoundItem) -> bool {
    storage.wanted().is_none_or(|want| storage_class(&item.storage) == want)
}

/// The next page loads when the rows drawn come within one viewport (the rows drawn) of the end of the list.
pub fn near_end(range_end: usize, drawn: usize, held: usize) -> bool {
    range_end + drawn.max(1) >= held
}

/// The variant the pane stands on, kept within the definition's variants.
pub fn clamp_variant(variant: usize, variants: i32) -> usize {
    variant.min(usize::try_from(variants.max(1)).unwrap_or(1) - 1)
}

/// Where the list stands while the helper is asked for pages: it is asked again until [`PAGE_GOAL`] rows (counted from
/// the load that began) pass the filters, or it runs out. Pure, so the fill loop is testable without a helper.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Paging {
    /// Rows the helper has handed over so far (the next request's offset).
    pub offset: usize,
    /// Rows the helper says match its own filters.
    pub total: usize,
    /// The helper has no more.
    pub exhausted: bool,
    /// Rows this load still wants to add.
    pub want: usize,
}

impl Paging {
    /// A fresh query: the list starts over.
    pub fn reset(&mut self) {
        *self = Paging::default();
    }

    /// A load begins (the first page of a query, or the next one on scrolling) wanting `goal` more rows. False when
    /// the helper has nothing more to give.
    pub fn begin(&mut self, goal: usize) -> bool {
        if self.exhausted {
            return false;
        }
        self.want = goal;
        true
    }

    /// A page of `got` rows came back, `kept` of which pass the client's filter. True when the helper is to be asked again.
    pub fn page(&mut self, total: usize, got: usize, kept: usize) -> bool {
        self.total = total;
        self.offset += got;
        if got == 0 || self.offset >= total {
            self.exhausted = true;
        }
        self.want = self.want.saturating_sub(kept);
        self.want > 0 && !self.exhausted
    }
}

/// What the play button is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlayState {
    #[default]
    Idle,
    Reading,
    Playing,
}

/// The pane's Play / Stop flow (AP-SND-21, -22). A token names each play, so a late export or timer for an old
/// selection or an old press is ignored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Playback {
    pub state: PlayState,
    pub token: u64,
    pub text: String,
}

impl Playback {
    /// The button: Play, then "Reading…" while the helper exports, then Stop.
    pub fn label(&self) -> &'static str {
        match self.state {
            PlayState::Idle => "Play",
            PlayState::Reading => "Reading…",
            PlayState::Playing => "Stop",
        }
    }

    /// Play was pressed on `variant` (0-based). Returns the token the export answers to.
    pub fn begin(&mut self, variant: usize) -> u64 {
        self.token += 1;
        self.state = PlayState::Reading;
        self.text = if variant > 0 { format!("Reading variant {} from the zone…", variant + 1) } else { "Reading the sound…".to_owned() };
        self.token
    }

    /// The export finished: true when it is still wanted and the sound is to start.
    pub fn exported(&mut self, token: u64, def: &StockSoundDef) -> bool {
        if token != self.token || self.state != PlayState::Reading {
            return false;
        }
        self.state = PlayState::Playing;
        self.text = playing_text(def);
        true
    }

    /// The helper failed: its words show in the line.
    pub fn failed(&mut self, token: u64, message: String) {
        if token == self.token {
            self.state = PlayState::Idle;
            self.text = message;
        }
    }

    /// The sound ran out by itself (or its timer did).
    pub fn ended(&mut self, token: u64) -> bool {
        if token != self.token || self.state != PlayState::Playing {
            return false;
        }
        self.state = PlayState::Idle;
        self.text = "Played".to_owned();
        true
    }

    /// Stop was pressed (or Play again while reading).
    pub fn stop(&mut self) {
        self.token += 1;
        self.state = PlayState::Idle;
        self.text = "Stopped".to_owned();
    }

    /// The selection changed, or the window closed: playback stops at once and says nothing.
    pub fn reset(&mut self) {
        self.token += 1;
        self.state = PlayState::Idle;
        self.text.clear();
    }

    /// The output could not decode what is playing.
    pub fn undecodable(&mut self) {
        if self.state == PlayState::Playing {
            self.text = "This sound can't be played here (more than two channels).".to_owned();
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn item(v: serde_json::Value) -> StockSoundItem {
        StockSoundItem::parse(&v)
    }

    fn def(v: serde_json::Value) -> StockSoundDef {
        StockSoundDef::parse(&v)
    }

    #[test]
    fn ap_snd_19_lengths_read_like_0_4_4() {
        assert_eq!(duration(1250), "1.25 s");
        assert_eq!(duration(1000), "1.0 s");
        assert_eq!(duration(1200), "1.2 s");
        assert_eq!(duration(9_994), "9.99 s");
        assert_eq!(duration(42_000), "42 s");
        assert_eq!(duration(75_000), "1:15");
        assert_eq!(bytes(812), "812 B");
        assert_eq!(bytes(3482), "3.4 KB");
        assert_eq!(bytes(1_258_291), "1.2 MB");
    }

    #[test]
    fn ap_snd_19_a_row_names_its_zones_language_and_length() {
        let i = item(json!({"name": "wpn_fire", "zones": ["zm_castle", "core_ui"], "lang": "english", "variants": 8, "storage": "streamed", "has_audio": true, "duration_ms": 1250}));
        assert_eq!(zone_text(&i), "zm_castle +1");
        assert_eq!(lang_text(&i), "english");
        assert_eq!(variants_text(&i), "8");
        assert_eq!(storage_text(&i), "streamed");
        assert_eq!(length_text(&i), "1.25 s");
        let n = item(json!({"name": "x", "has_audio": false}));
        assert_eq!(length_text(&n), "no audio");
        assert_eq!(lang_text(&n), "");
        assert_eq!(storage_text(&n), "");
    }

    #[test]
    fn ap_snd_17_the_count_line() {
        assert_eq!(count_text(120, 50_000, false, Storage::Any, false), "120 of 50,000 sounds");
        assert_eq!(count_text(1, 1, false, Storage::Any, true), "1 sound");
        assert_eq!(count_text(7, 7, true, Storage::Any, true), "7 definitions");
        assert_eq!(count_text(30, 900, false, Storage::Loaded, false), "30 loaded so far, of 900");
        assert_eq!(count_text(30, 900, false, Storage::Streamed, true), "30 sounds");
        assert_eq!(storage_class("primed"), "streamed");
        assert_eq!(storage_class("unknown"), "loaded");
    }

    #[test]
    fn ap_snd_18_why_a_list_is_empty_or_cannot_load() {
        assert_eq!(empty_note(true), "No sound matches. Clear the filters to see them all.");
        assert_eq!(empty_note(false), "The index has no sound aliases.");
        assert_eq!(
            friendly(&StockError::helper("unknown method: sounds")),
            "This stocklib.exe is older than Apex and can't list sounds. Update it from Components."
        );
        assert_eq!(
            friendly(&StockError::helper("the index has no sound tables; build the index again")),
            "The index was made before sounds were added. Build the index again from Components."
        );
        assert_eq!(friendly(&StockError::helper("disk on fire")), "disk on fire");
    }

    #[test]
    fn ap_snd_20_the_details_list_the_definition_read_only() {
        let d = def(json!({"name": "wpn_fire", "zone": "zm_a", "bank": "b", "lang": "all", "hash": "0x1", "variants": 2, "storage": "loaded", "status": "ok",
            "duration_ms": 1200, "channels": 2, "rate": 48000, "format": "flac", "size": 12_000, "bank_file": "b.sabl", "looping": true}));
        let f = fields_of(&d);
        let labels: Vec<_> = f.iter().map(|(l, _)| *l).collect();
        assert_eq!(
            labels,
            ["Alias", "Name hash", "Zone", "Bank", "Language", "Storage", "Looping", "Variants", "First file", "Audio", "In bank file", "Secondary alias", "Stop alias", "Duck", "Facial animation"]
        );
        let get = |l: &str| f.iter().find(|(k, _)| *k == l).map(|(_, v)| v.as_str()).unwrap();
        assert_eq!(get("Audio"), "1.2 s · stereo · 48 kHz · flac · 11.7 KB");
        assert_eq!(get("Language"), "neutral (all)");
        assert_eq!(get("First file"), "none");
        let silent = def(json!({"name": "x", "status": "no_audio"}));
        assert_eq!(fields_of(&silent).iter().find(|(k, _)| *k == "Audio").unwrap().1, "not found in any bank");
        assert!(!fields_of(&silent).iter().any(|(k, _)| *k == "In bank file"));
    }

    #[test]
    fn ap_snd_20_the_pane_lists_the_rows_language_and_picks_the_first_with_audio() {
        let defs = vec![
            def(json!({"name": "n", "zone": "a", "lang": "all", "status": "no_audio"})),
            def(json!({"name": "n", "zone": "b", "lang": "all", "status": "ok"})),
            def(json!({"name": "n", "zone": "c", "lang": "english", "status": "ok"})),
        ];
        let row = item(json!({"name": "n", "lang": "all", "zones": ["a", "b"]}));
        let (mine, at) = definitions_for(&defs, &row, false);
        assert_eq!(mine.len(), 2);
        assert_eq!(at, Some(1));
        let each = item(json!({"name": "n", "lang": "all", "zone": "b"}));
        let (mine, at) = definitions_for(&defs, &each, true);
        assert_eq!(mine[0].zone, "b", "the row's own zone first");
        assert_eq!(at, Some(0));
        let other = item(json!({"name": "n", "lang": "french"}));
        assert_eq!(definitions_for(&defs, &other, false).0.len(), 3, "no definition in the row's language: all of them");
        assert_eq!(definitions_for(&[], &row, false), (Vec::new(), None));
    }

    #[test]
    fn ap_snd_24_create_local_copy_says_why_it_is_off() {
        let ok = def(json!({"name": "x", "status": "ok", "lang": "all"}));
        assert!(can_copy(Some(&ok)));
        assert_eq!(copy_tip(Some(&ok)), "Copy the audio into sound_assets and add the alias to a soundalias CSV.");
        let none = def(json!({"name": "x", "status": "no_audio", "lang": "all"}));
        assert!(!can_copy(Some(&none)));
        assert_eq!(copy_tip(Some(&none)), "This sound's audio was not found, so there is nothing to copy.");
        let loc = def(json!({"name": "x", "status": "ok", "lang": "french"}));
        assert!(!can_copy(Some(&loc)));
        assert_eq!(copy_tip(Some(&loc)), "Localized sounds can't be copied yet: their files belong under soundloc_assets.");
        assert_eq!(copy_tip(None), "");
    }

    #[test]
    fn ap_snd_23_variants_step_and_wrap() {
        assert_eq!(step_variant(0, 3, false), 2);
        assert_eq!(step_variant(2, 3, true), 0);
        assert_eq!(variant_text(&def(json!({"name": "x", "variants": 8})), 2), "Variant 3 of 8");
        assert_eq!(variant_text(&def(json!({"name": "x", "variants": 1})), 0), "");
    }

    #[test]
    fn ap_snd_21_a_played_sound_ends_after_its_length_up_to_twenty_seconds() {
        assert_eq!(play_wait_ms(100), 300);
        assert_eq!(play_wait_ms(1200), 1400);
        assert_eq!(play_wait_ms(90_000), 20_200);
        assert_eq!(playing_text(&def(json!({"name": "x", "duration_ms": 1200}))), "Playing 1.2 s");
        assert_eq!(playing_text(&def(json!({"name": "x", "duration_ms": 1200, "looping": true}))), "Playing 1.2 s (it loops in the game)");
    }

    fn storage_item(storage: &str) -> StockSoundItem {
        item(json!({"name": "n", "storage": storage}))
    }

    #[test]
    fn ap_snd_15_the_search_waits_180_ms_and_only_a_new_text_is_a_new_question() {
        assert_eq!(SEARCH_DEBOUNCE_MS, 180);
        assert!(query_changed("wpn", "wpn_fire"));
        assert!(!query_changed("wpn", "  wpn "), "trimmed text the last query used is not a new one");
        assert!(query_changed("wpn", ""));
    }

    #[test]
    fn ap_snd_15_storage_is_applied_on_the_client_primed_streams_and_unknown_loads() {
        assert!(keeps(Storage::Any, &storage_item("anything")));
        assert!(keeps(Storage::Streamed, &storage_item("primed")));
        assert!(keeps(Storage::Streamed, &storage_item("streamed")));
        assert!(!keeps(Storage::Streamed, &storage_item("loaded")));
        assert!(keeps(Storage::Loaded, &storage_item("unknown")));
        assert!(keeps(Storage::Loaded, &storage_item("loaded")));
        assert!(!keeps(Storage::Loaded, &storage_item("primed")));
    }

    /// Drives `Paging` the way the view does, over a helper that holds `total` rows of which every `nth` is streamed.
    fn load(paging: &mut Paging, total: usize, nth: usize, storage: Storage) -> (usize, usize) {
        let (mut kept_rows, mut asks) = (0, 0);
        if !paging.begin(PAGE_GOAL) {
            return (0, 0);
        }
        loop {
            asks += 1;
            let start = paging.offset;
            let got = PAGE_SIZE.min(total.saturating_sub(start));
            let kept = (start..start + got)
                .filter(|i| keeps(storage, &storage_item(if i % nth == 0 { "streamed" } else { "loaded" })))
                .count();
            kept_rows += kept;
            if !paging.page(total, got, kept) {
                return (kept_rows, asks);
            }
        }
    }

    #[test]
    fn ap_snd_16_a_load_asks_for_pages_of_200_until_120_pass_or_the_helper_runs_out() {
        let mut p = Paging::default();
        assert_eq!(load(&mut p, 50_000, 1, Storage::Any), (200, 1), "one page already holds the goal");
        assert_eq!(p.offset, 200);
        // One in ten is streamed: 200 rows hold 20, so six pages are needed for 120.
        let mut p = Paging::default();
        let (kept, asks) = load(&mut p, 50_000, 10, Storage::Streamed);
        assert_eq!((kept >= PAGE_GOAL, asks), (true, 6));
        // Later pages keep going: the next load wants 120 more, not "stop at 120 held".
        let (kept2, asks2) = load(&mut p, 50_000, 10, Storage::Streamed);
        assert!(kept2 >= PAGE_GOAL && asks2 >= 6, "{kept2} {asks2}");
        // Running out: three rows, one ask, then exhausted and nothing more to ask.
        let mut p = Paging::default();
        assert_eq!(load(&mut p, 3, 1, Storage::Any), (3, 1));
        assert!(p.exhausted);
        assert!(!p.begin(PAGE_GOAL));
        p.reset();
        assert!(p.begin(PAGE_GOAL), "a new query starts over");
    }

    #[test]
    fn ap_snd_16_the_next_page_loads_one_viewport_from_the_end() {
        assert!(!near_end(90, 30, 200));
        assert!(near_end(170, 30, 200));
        assert!(near_end(200, 30, 200));
        assert!(!near_end(100, 30, 200));
        assert!(near_end(150, 50, 200), "a taller viewport looks further ahead");
    }

    #[test]
    fn ap_snd_21_play_goes_reading_playing_stop_and_ends_by_itself() {
        let d = def(json!({"name": "x", "duration_ms": 1200, "status": "ok"}));
        let mut p = Playback::default();
        assert_eq!(p.label(), "Play");
        let t = p.begin(0);
        assert_eq!((p.label(), p.text.as_str()), ("Reading…", "Reading the sound…"));
        assert!(p.exported(t, &d));
        assert_eq!((p.label(), p.text.as_str()), ("Stop", "Playing 1.2 s"));
        assert!(p.ended(t));
        assert_eq!((p.label(), p.text.as_str()), ("Play", "Played"));
        let t = p.begin(2);
        assert_eq!(p.text, "Reading variant 3 from the zone…");
        p.failed(t, "disk on fire".into());
        assert_eq!((p.state, p.text.as_str()), (PlayState::Idle, "disk on fire"));
        let t = p.begin(0);
        p.exported(t, &d);
        p.stop();
        assert_eq!((p.state, p.text.as_str()), (PlayState::Idle, "Stopped"));
        let t = p.begin(0);
        p.exported(t, &d);
        p.undecodable();
        assert_eq!(p.text, "This sound can't be played here (more than two channels).");
    }

    #[test]
    fn ap_snd_22_a_new_selection_stops_at_once_and_a_late_export_is_ignored() {
        let d = def(json!({"name": "x", "duration_ms": 1200}));
        let mut p = Playback::default();
        let old = p.begin(0);
        p.reset();
        assert_eq!((p.state, p.text.as_str()), (PlayState::Idle, ""));
        assert!(!p.exported(old, &d), "the export for the old selection arrives late");
        assert_eq!(p.state, PlayState::Idle);
        p.failed(old, "late".into());
        assert_eq!(p.text, "", "a late failure is ignored too");
        let t = p.begin(0);
        p.exported(t, &d);
        p.reset();
        assert!(!p.ended(t));
        let first = p.begin(0);
        p.stop();
        let second = p.begin(0);
        assert!(!p.exported(first, &d));
        assert!(p.exported(second, &d));
    }

    #[test]
    fn ap_snd_24_the_copy_buttons_variant_stays_within_the_definition() {
        assert_eq!(clamp_variant(5, 3), 2);
        assert_eq!(clamp_variant(1, 3), 1);
        assert_eq!(clamp_variant(4, 0), 0);
    }
}
