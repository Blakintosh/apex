//! Suggestions for the search boxes (the Explorer's and the search dialog's): focusing an empty box or typing part of a
//! filter prefix lists the prefixes with what each does; after `gdt:`, `type:` or `is:` it lists the values the loaded
//! project has, with their counts; a `type:` or `gdt:` value is offered as typed first, so Enter keeps it and the names it
//! matches are below. ↑/↓ move, Tab or Enter completes the highlighted entry, Esc closes.
//!
//! What is suggested and what completing does are plain functions over the text, so both boxes behave alike and the
//! logic is tested without a window. `suggest_view.rs` draws the popup.

use ap_model::query;
use titanium::actions::gpui::Keystroke;

use super::filters::Options;

/// The most values listed at once; the rest are a count, and typing narrows them.
pub const VALUE_LIMIT: usize = 8;

/// A filter prefix the search understands (the language `ap_model::query` parses).
pub struct Prefix {
    pub name: &'static str,
    pub alias: &'static str,
    pub detail: &'static str,
}

pub const PREFIXES: [Prefix; 4] = [
    Prefix { name: "type:", alias: "t:", detail: "Only one asset type, e.g. xanim" },
    Prefix { name: "gdt:", alias: "g:", detail: "Assets in a GDT; space separates several" },
    Prefix { name: "prop:", alias: "p:", detail: "A property equals a value, e.g. prop:fireType=Full Auto" },
    Prefix { name: "is:", alias: "", detail: "changed · off-default · problems" },
];

/// What `is:` takes.
const IS_VALUES: [(&str, &str); 3] = [
    ("changed", "Edited in this session"),
    ("off-default", "Some value differs from its default"),
    ("problems", "Has validation problems"),
];

/// One line of the popup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// `type:` for a prefix; `xanim` for a value.
    pub label: String,
    pub detail: String,
    pub count: Option<usize>,
    /// What replaces the token being typed when this entry is completed: `type:` for a prefix, `type:xanim ` (with the
    /// space that ends it) for a value.
    pub insert: String,
    /// A prefix rather than a value.
    pub prefix: bool,
}

/// What a box suggests for its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestions {
    pub heading: &'static str,
    pub entries: Vec<Entry>,
    /// Where the token being typed starts in the text (bytes); completing replaces from here to the end.
    pub start: usize,
    /// Values matching beyond those listed.
    pub more: usize,
}

/// The token at the end of `text`: where it starts and what it says. Quotes keep a value with spaces together; text
/// ending in a space (outside a quote) ends in an empty token.
fn last_token(text: &str) -> (usize, &str) {
    let mut start = text.len();
    let mut in_quotes = false;
    let mut in_token = false;
    for (i, c) in text.char_indices() {
        if c == '"' {
            if !in_token {
                start = i;
                in_token = true;
            }
            in_quotes = !in_quotes;
        } else if c.is_whitespace() && !in_quotes {
            in_token = false;
            start = text.len();
        } else if !in_token {
            start = i;
            in_token = true;
        }
    }
    if in_token { (start, &text[start..]) } else { (text.len(), "") }
}

/// The suggestions for `text` with the caret at its end; `None` when there is nothing to offer.
pub fn suggest(text: &str, options: &Options) -> Option<Suggestions> {
    let (start, token) = last_token(text);
    let Some(colon) = token.find(':') else {
        // No colon yet: an empty box lists every prefix, a few letters the prefixes they begin.
        let typed = token.to_ascii_lowercase();
        if typed.is_empty() && !text.trim().is_empty() {
            return None;
        }
        let entries: Vec<Entry> = PREFIXES
            .iter()
            .filter(|p| typed.is_empty() || p.name.starts_with(&typed) || (!p.alias.is_empty() && p.alias.starts_with(&typed)))
            .map(|p| Entry {
                label: p.name.to_owned(),
                detail: p.detail.to_owned(),
                count: None,
                insert: p.name.to_owned(),
                prefix: true,
            })
            .collect();
        return (!entries.is_empty()).then_some(Suggestions { heading: "Filters", entries, start, more: 0 });
    };
    let prefix = token[..colon].to_ascii_lowercase();
    let value = token[colon + 1..].trim_start_matches('"').to_ascii_lowercase();
    // What the list is of, for the typed value's own entry ("Every GDT whose name has “uzu”").
    let mut kind = "";
    let (heading, mut entries): (&'static str, Vec<Entry>) = match prefix.as_str() {
        "type" | "t" => {
            kind = "type";
            let found = ranked(options.types.iter().map(|t| (t.label.to_ascii_lowercase(), t)), &value);
            ("Asset types", found.into_iter().map(|t| value_entry(&t.label, "", Some(t.count), &t.token)).collect())
        }
        "gdt" | "g" => {
            kind = "GDT";
            let found = ranked(options.gdts.iter().map(|g| (g.tip.to_ascii_lowercase(), g)), &value);
            ("GDTs", found.into_iter().map(|g| value_entry(&g.label, &g.folder, Some(g.count), &g.token)).collect())
        }
        "is" | "has" => {
            let wanted = IS_VALUES.iter().filter(|(name, _)| prefix == "is" || *name == "problems");
            let found = ranked(wanted.map(|v| (v.0.to_owned(), v)), &value);
            ("Only", found.into_iter().map(|(name, detail)| value_entry(name, detail, None, &format!("{prefix}:{name}"))).collect())
        }
        _ => return None,
    };
    if entries.is_empty() {
        return None;
    }
    let more = entries.len().saturating_sub(VALUE_LIMIT);
    entries.truncate(VALUE_LIMIT);
    // A type or GDT value being typed is itself the first entry, so Enter keeps `gdt:uzu` as typed and the names it
    // matches are below it to pick. Not when it already names one of them exactly: that entry is the same filter.
    let exact = entries.iter().any(|e| e.label.eq_ignore_ascii_case(&value));
    if !kind.is_empty() && !value.is_empty() && !exact {
        let closed = if query::has_open_quote(token) { format!("{token}\"") } else { token.to_owned() };
        let detail = format!("Every {kind} whose name has “{}”", closed[colon + 1..].trim_matches('"'));
        entries.insert(0, Entry { label: closed.clone(), detail, count: None, insert: format!("{closed} "), prefix: false });
    }
    Some(Suggestions { heading, entries, start, more })
}

/// The items whose key contains `value`, those it begins first, each group in the order given.
fn ranked<T>(items: impl Iterator<Item = (String, T)>, value: &str) -> Vec<T> {
    let (mut begins, mut contains) = (Vec::new(), Vec::new());
    for (key, item) in items {
        // A GDT's key is its path, so `zm_w` should find `source_data/zm/zm_weapons.gdt` and not only a path start.
        let name = key.rsplit(['/', '\\']).next().unwrap_or(&key);
        if value.is_empty() || name.starts_with(value) {
            begins.push(item);
        } else if key.contains(value) {
            contains.push(item);
        }
    }
    begins.extend(contains);
    begins
}

fn value_entry(label: &str, detail: &str, count: Option<usize>, token: &str) -> Entry {
    Entry { label: label.to_owned(), detail: detail.to_owned(), count, insert: format!("{token} "), prefix: false }
}

/// `text` with entry `index` of `suggestions` completed in place of the token being typed.
pub fn complete(text: &str, suggestions: &Suggestions, index: usize) -> Option<String> {
    let entry = suggestions.entries.get(index)?;
    Some(format!("{}{}", &text[..suggestions.start.min(text.len())], entry.insert))
}

/// The keys a suggestion list answers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Tab,
    Enter,
    Esc,
}

impl Key {
    /// The key if it is a bare one the list answers to (a modified key is the box's or the app's own).
    pub fn of(keystroke: &Keystroke) -> Option<Key> {
        if keystroke.modifiers.modified() {
            return None;
        }
        match keystroke.key.as_str() {
            "up" => Some(Key::Up),
            "down" => Some(Key::Down),
            "tab" => Some(Key::Tab),
            "enter" => Some(Key::Enter),
            "escape" => Some(Key::Esc),
            _ => None,
        }
    }
}

/// What a key did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The list is not showing, or the key is not its own: the box handles it.
    Pass,
    /// The list took it (moved, or closed).
    Taken,
    /// The box's text becomes this.
    Complete(String),
}

/// Which entry is highlighted and whether Esc closed the list, for one box.
#[derive(Default, Debug)]
pub struct Pick {
    text: String,
    selected: usize,
    closed: bool,
    /// An entry was just completed: the list stays closed while the box holds only finished filters (a completed value
    /// becomes a chip and leaves the box empty), and opens again with the next thing typed.
    settled: bool,
}

impl Pick {
    /// Follows the box's text: a change puts the highlight back on the first entry and opens the list again, unless
    /// an entry was just completed and nothing has been typed since.
    fn sync(&mut self, text: &str) {
        if self.text != text {
            self.text = text.to_owned();
            self.selected = 0;
            self.settled &= text.is_empty() || text.ends_with(' ');
            self.closed = self.settled;
        }
    }

    /// An entry was completed (Tab, Enter or a click): the list closes until something is typed.
    pub fn completed(&mut self) {
        self.closed = true;
        self.settled = true;
    }

    /// What the list shows for `text`, and the highlighted entry; `None` while it is closed or has nothing.
    pub fn view(&mut self, text: &str, options: &Options) -> Option<(Suggestions, usize)> {
        self.sync(text);
        if self.closed {
            return None;
        }
        let suggestions = suggest(text, options)?;
        self.selected = self.selected.min(suggestions.entries.len() - 1);
        Some((suggestions, self.selected))
    }

    /// A key pressed in the box showing `text`.
    pub fn press(&mut self, key: Key, text: &str, options: &Options) -> Reply {
        let Some((suggestions, selected)) = self.view(text, options) else { return Reply::Pass };
        let len = suggestions.entries.len();
        match key {
            Key::Down => self.selected = (selected + 1) % len,
            Key::Up => self.selected = (selected + len - 1) % len,
            Key::Esc => self.closed = true,
            Key::Tab | Key::Enter => {
                let Some(next) = complete(text, &suggestions, selected) else { return Reply::Pass };
                self.completed();
                return Reply::Complete(next);
            }
        }
        Reply::Taken
    }
}

/// Backspace in a box whose text ends in a finished filter and the space after it removes the whole filter, as it
/// removes a chip in the Explorer's box. `None` when the text does not end that way.
pub fn backspace_filter(text: &str) -> Option<String> {
    let body = text.strip_suffix(' ')?;
    let (start, token) = last_token(body);
    let parsed = query::parse(token);
    (parsed.len() == 1 && parsed[0].kind != query::TokenKind::Name).then(|| text[..start].to_owned())
}

#[cfg(test)]
mod tests {
    use super::super::filters::{GdtOption, TypeOption};
    use super::*;

    fn options() -> Options {
        let ty = |label: &str, count: usize| TypeOption {
            label: label.into(),
            count,
            token: format!("type:{label}"),
            value: label.to_ascii_lowercase(),
        };
        let gdt = |tip: &str, count: usize| {
            let short = query::short_gdt(tip);
            let token = if short.contains(' ') { format!("gdt:\"{short}\"") } else { format!("gdt:{short}") };
            GdtOption {
                label: short.into(),
                folder: query::gdt_folder(tip).into(),
                tip: tip.into(),
                count,
                token,
                value: short.to_ascii_lowercase(),
            }
        };
        Options {
            types: vec![ty("xanim", 40), ty("weapon", 12), ty("xmodel", 9), ty("weaponcamo", 3)],
            gdts: vec![gdt("source_data/anov94.gdt", 30), gdt("source_data/zm/zm weapons.gdt", 20), gdt("source_data/zm/zm_castle.gdt", 5)],
        }
    }

    fn labels(s: &Suggestions) -> Vec<&str> {
        s.entries.iter().map(|e| e.label.as_str()).collect()
    }

    #[test]
    fn ap_srch_16_an_empty_box_lists_every_prefix() {
        let s = suggest("", &options()).unwrap();
        assert_eq!(labels(&s), ["type:", "gdt:", "prop:", "is:"]);
        assert!(s.entries.iter().all(|e| e.prefix && !e.detail.is_empty()));
        assert_eq!(s.start, 0);
    }

    #[test]
    fn ap_srch_16_part_of_a_prefix_lists_the_prefixes_it_begins() {
        assert_eq!(labels(&suggest("ty", &options()).unwrap()), ["type:"]);
        assert_eq!(labels(&suggest("t", &options()).unwrap()), ["type:"]);
        assert_eq!(labels(&suggest("P", &options()).unwrap()), ["prop:"]);
        assert_eq!(labels(&suggest("i", &options()).unwrap()), ["is:"]);
        assert!(suggest("ak47", &options()).is_none(), "a name word is not a prefix");
    }

    #[test]
    fn ap_srch_16_only_the_last_word_is_completed_and_a_space_after_text_offers_nothing() {
        let s = suggest("ak47 ty", &options()).unwrap();
        assert_eq!(s.start, 5);
        assert_eq!(complete("ak47 ty", &s, 0).unwrap(), "ak47 type:");
        assert!(suggest("ak47 ", &options()).is_none());
        assert!(suggest("type:xanim ", &options()).is_none());
    }

    #[test]
    fn ap_srch_16_a_value_prefix_lists_the_projects_values_with_counts() {
        let types = suggest("type:", &options()).unwrap();
        assert_eq!(labels(&types), ["xanim", "weapon", "xmodel", "weaponcamo"]);
        assert_eq!(types.entries[0].count, Some(40));
        assert_eq!(types.heading, "Asset types");
        let narrowed = suggest("type:wea", &options()).unwrap();
        assert_eq!(labels(&narrowed), ["type:wea", "weapon", "weaponcamo"], "what was typed, then what it matches");
        let gdts = suggest("gdt:", &options()).unwrap();
        assert_eq!(labels(&gdts), ["anov94", "zm weapons", "zm_castle"]);
        assert_eq!(gdts.entries[0].detail, "source_data");
        assert!(suggest("prop:", &options()).is_none(), "property keys are not listed");
        assert!(suggest("nope:", &options()).is_none());
    }

    #[test]
    fn ap_srch_16_a_short_prefix_alias_and_any_case_work() {
        assert_eq!(labels(&suggest("T:XM", &options()).unwrap()), ["T:XM", "xmodel"]);
        assert_eq!(labels(&suggest("g:anov", &options()).unwrap()), ["g:anov", "anov94"]);
    }

    #[test]
    fn ap_srch_16_a_gdt_is_found_by_its_name_or_any_part_of_its_path() {
        assert_eq!(labels(&suggest("gdt:zm_c", &options()).unwrap())[1..], ["zm_castle"]);
        // Begins the file name first, then contains.
        assert_eq!(labels(&suggest("gdt:zm", &options()).unwrap())[1..], ["zm weapons", "zm_castle"]);
        assert_eq!(labels(&suggest("gdt:source_data/zm", &options()).unwrap())[1..], ["zm weapons", "zm_castle"]);
        assert_eq!(labels(&suggest("gdt:castle", &options()).unwrap())[1..], ["zm_castle"]);
    }

    #[test]
    fn ap_srch_16_is_lists_the_three_states_and_has_only_problems() {
        assert_eq!(labels(&suggest("is:", &options()).unwrap()), ["changed", "off-default", "problems"]);
        assert_eq!(labels(&suggest("is:ch", &options()).unwrap()), ["changed"]);
        assert_eq!(labels(&suggest("has:", &options()).unwrap()), ["problems"]);
        assert_eq!(complete("is:ch", &suggest("is:ch", &options()).unwrap(), 0).unwrap(), "is:changed ");
    }

    #[test]
    fn ap_srch_16_completing_a_value_writes_the_token_and_the_space_that_ends_it() {
        let s = suggest("gdt:anov", &options()).unwrap();
        assert_eq!(complete("gdt:anov", &s, 1).unwrap(), "gdt:anov94 ");
        let s = suggest("type:wea", &options()).unwrap();
        assert_eq!(complete("type:wea", &s, 2).unwrap(), "type:weaponcamo ");
        assert!(complete("type:wea", &s, 5).is_none());
    }

    #[test]
    fn enter_keeps_a_typed_type_or_gdt_value_as_it_is_and_the_matches_are_below() {
        let o = options();
        let s = suggest("gdt:anov", &o).unwrap();
        assert_eq!(s.entries[0].detail, "Every GDT whose name has “anov”");
        assert_eq!(Pick::default().press(Key::Enter, "gdt:anov", &o), Reply::Complete("gdt:anov ".into()));
        let mut pick = Pick::default();
        pick.press(Key::Down, "gdt:anov", &o);
        assert_eq!(pick.press(Key::Enter, "gdt:anov", &o), Reply::Complete("gdt:anov94 ".into()), "down picks a match");
        assert_eq!(labels(&suggest("gdt:ANOV94", &o).unwrap()), ["anov94"], "naming one exactly adds nothing");
        assert_eq!(labels(&suggest("is:ch", &o).unwrap()), ["changed"], "is: has fixed values");
        assert!(!labels(&suggest("gdt:", &o).unwrap()).contains(&"gdt:"), "nothing typed yet");
    }

    #[test]
    fn after_enter_the_list_stays_closed_until_something_is_typed() {
        let o = options();
        let mut pick = Pick::default();
        assert_eq!(pick.press(Key::Enter, "gdt:anov", &o), Reply::Complete("gdt:anov ".into()));
        assert!(pick.view("gdt:anov ", &o).is_none(), "the completed text");
        assert!(pick.view("", &o).is_none(), "the value became a chip: an empty box lists no prefixes");
        assert!(pick.view("t", &o).is_some(), "typing opens it again");
        // Completing a prefix leaves the list open on its values.
        let mut pick = Pick::default();
        assert_eq!(pick.press(Key::Enter, "gd", &o), Reply::Complete("gdt:".into()));
        assert!(pick.view("gdt:", &o).is_some());
    }

    #[test]
    fn ap_srch_16_a_quoted_value_with_a_space_is_one_token() {
        let s = suggest("type:xanim gdt:\"zm w", &options()).unwrap();
        assert_eq!(labels(&s), ["gdt:\"zm w\"", "zm weapons"], "the typed value's quote is closed");
        assert_eq!(complete("type:xanim gdt:\"zm w", &s, 0).unwrap(), "type:xanim gdt:\"zm w\" ");
        assert_eq!(complete("type:xanim gdt:\"zm w", &s, 1).unwrap(), "type:xanim gdt:\"zm weapons\" ");
    }

    #[test]
    fn ap_srch_16_a_long_list_stops_at_the_limit_and_counts_the_rest() {
        let mut o = options();
        o.types = (0..20)
            .map(|i| TypeOption { label: format!("t{i}"), count: 1, token: format!("type:t{i}"), value: format!("t{i}") })
            .collect();
        let s = suggest("type:", &o).unwrap();
        assert_eq!(s.entries.len(), VALUE_LIMIT);
        assert_eq!(s.more, 12);
    }

    #[test]
    fn ap_srch_16_arrows_move_wrapping_and_tab_or_enter_complete_the_highlight() {
        let o = options();
        let mut pick = Pick::default();
        assert_eq!(pick.press(Key::Up, "type:", &o), Reply::Taken);
        assert_eq!(pick.view("type:", &o).unwrap().1, 3, "up from the first wraps to the last");
        assert_eq!(pick.press(Key::Down, "type:", &o), Reply::Taken);
        assert_eq!(pick.view("type:", &o).unwrap().1, 0);
        pick.press(Key::Down, "type:", &o);
        let mut tab = std::mem::take(&mut pick);
        let mut enter = Pick { selected: tab.selected, text: tab.text.clone(), ..Pick::default() };
        assert_eq!(tab.press(Key::Tab, "type:", &o), Reply::Complete("type:weapon ".into()));
        assert_eq!(enter.press(Key::Enter, "type:", &o), Reply::Complete("type:weapon ".into()));
        assert_eq!(tab.press(Key::Enter, "type:", &o), Reply::Pass, "completing closed the list");
    }

    #[test]
    fn ap_srch_16_typing_puts_the_highlight_back_and_esc_closes_until_the_text_changes() {
        let o = options();
        let mut pick = Pick::default();
        pick.press(Key::Down, "type:", &o);
        assert_eq!(pick.view("type:w", &o).unwrap().1, 0, "new text, first entry");
        assert_eq!(pick.press(Key::Esc, "type:w", &o), Reply::Taken);
        assert!(pick.view("type:w", &o).is_none());
        assert_eq!(pick.press(Key::Enter, "type:w", &o), Reply::Pass, "closed, so Enter is the box's");
        assert!(pick.view("type:we", &o).is_some(), "typing opens it again");
    }

    #[test]
    fn ap_srch_16_keys_pass_when_there_is_nothing_to_suggest() {
        let mut pick = Pick::default();
        assert_eq!(pick.press(Key::Enter, "ak47", &options()), Reply::Pass);
        assert_eq!(pick.press(Key::Esc, "ak47", &options()), Reply::Pass);
    }

    #[test]
    fn ap_srch_16_backspace_after_a_finished_filter_removes_all_of_it() {
        assert_eq!(backspace_filter("ak47 gdt:anov94 ").as_deref(), Some("ak47 "));
        assert_eq!(backspace_filter("type:xanim ").as_deref(), Some(""));
        assert_eq!(backspace_filter("prop:damage>=100 ").as_deref(), Some(""));
        assert_eq!(backspace_filter("gdt:\"zm weapons\" ").as_deref(), Some(""));
        assert!(backspace_filter("ak47 ").is_none(), "a name word is deleted a letter at a time");
        assert!(backspace_filter("type:xanim").is_none(), "no space yet: the filter is still being typed");
    }
}
