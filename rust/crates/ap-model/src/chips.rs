//! A query as a search box shows it (C# `ViewModels/QueryChips.cs`): the filters as chips, the name words as text.
//!
//! Typed syntax turns into a chip once it is finished (a space after it), so typing `type:xanim ` and picking xanim end
//! in the same place. [`QueryChips::query`] is the query language [`crate::query`] reads; the order of chips and words
//! never changes its meaning. The model holds no UI: every method that changes something says so by its return value,
//! and the caller raises its own "changed".

use ap_gdf::ci::eq_ignore_case;

use crate::query::{self, QueryToken, TokenKind, has_open_quote};

/// What a chip draws before its label.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ChipGlyph {
    /// The glyph and colour of this asset type.
    Type(String),
    /// The GDT mark `▣`.
    Gdt,
    /// No glyph.
    None,
}

/// One filter in a search box, shown as a chip: `type:xanim`, `gdt:blak_wpn_mg42_anims`, `is:changed`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SearchChip {
    pub token: QueryToken,
}

impl SearchChip {
    pub fn new(token: QueryToken) -> Self {
        SearchChip { token }
    }

    /// The filter as typed.
    pub fn raw(&self) -> &str {
        &self.token.raw
    }

    pub fn kind(&self) -> TokenKind {
        self.token.kind
    }

    pub fn glyph(&self) -> ChipGlyph {
        match self.token.kind {
            TokenKind::Type => ChipGlyph::Type(self.token.value.clone()),
            TokenKind::Gdt => ChipGlyph::Gdt,
            _ => ChipGlyph::None,
        }
    }

    /// The text on the chip: the type or GDT, "damage >= 100" (or "any property = 5"), "changed", "off-default",
    /// "problems".
    pub fn label(&self) -> String {
        let t = &self.token;
        match t.kind {
            TokenKind::Type | TokenKind::Gdt => t.value.clone(),
            TokenKind::Prop => {
                let key = if t.key.is_empty() { "any property" } else { t.key.as_str() };
                if t.op == query::PropOp::None {
                    key.to_owned()
                } else {
                    format!("{key} {} {}", t.op.as_str(), t.value)
                }
            }
            TokenKind::Changed => "changed".to_owned(),
            TokenKind::Modified => "off-default".to_owned(),
            TokenKind::Problems => "problems".to_owned(),
            TokenKind::Name => t.raw.clone(),
        }
    }

    /// The remove button's accessible name and tooltip.
    pub fn remove_name(&self) -> String {
        format!("Remove {}", self.token.raw)
    }
}

/// The one filter `raw` is: `Some` when it parses to exactly one token that is not a name word.
fn filter_of(raw: &str) -> Option<QueryToken> {
    let mut tokens = query::parse(raw);
    if tokens.len() == 1 && tokens[0].kind != TokenKind::Name { tokens.pop() } else { None }
}

/// The two filters mean the same: `is:modified` is `is:off-default`, `t:fx` is `type:fx`, values ignore case.
pub fn same_filter(a: &QueryToken, b: &QueryToken) -> bool {
    a.kind == b.kind
        && match a.kind {
            TokenKind::Changed | TokenKind::Modified | TokenKind::Problems => true,
            TokenKind::Prop => eq_ignore_case(&a.key, &b.key) && a.op == b.op && eq_ignore_case(&a.value, &b.value),
            _ => eq_ignore_case(&a.value, &b.value),
        }
}

/// A search box's contents: chips, then the words typed after them.
#[derive(Clone, Default, Debug)]
pub struct QueryChips {
    chips: Vec<SearchChip>,
    words: String,
}

impl QueryChips {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn chips(&self) -> &[SearchChip] {
        &self.chips
    }

    pub fn has_chips(&self) -> bool {
        !self.chips.is_empty()
    }

    /// The words typed after the chips, exactly as typed.
    pub fn words(&self) -> &str {
        &self.words
    }

    /// The query the chips and words say: the chips as typed, then the words.
    pub fn query(&self) -> String {
        let chips: Vec<&str> = self.chips.iter().map(SearchChip::raw).collect();
        let chips = chips.join(" ");
        match (chips.is_empty(), self.words.is_empty()) {
            (_, true) => chips,
            (true, false) => self.words.clone(),
            (false, false) => format!("{chips} {}", self.words),
        }
    }

    /// Shows `query`: its filters become chips, its name words the text. A repeated filter (the same text, ignoring
    /// case) is one chip.
    pub fn set_query(&mut self, query: &str) {
        let mut chips: Vec<SearchChip> = Vec::new();
        let mut words: Vec<String> = Vec::new();
        for raw in query::tokenize(query) {
            match filter_of(&raw) {
                Some(token) => {
                    if !chips.iter().any(|c| eq_ignore_case(c.raw(), &raw)) {
                        chips.push(SearchChip::new(token));
                    }
                }
                None => words.push(raw),
            }
        }
        // A query with no filters is shown exactly as typed (trailing space and all): it is the text in the box.
        self.words = if chips.is_empty() { query.to_owned() } else { words.join(" ") };
        self.chips = chips;
    }

    /// The text box now holds `text`. Its finished filters become chips at once; the text they came from leaves
    /// afterwards, with [`QueryChips::strip_finished_filters`], once the box has finished its own update (a text box
    /// ignores a new value pushed back while it is still writing the one just typed). True when chips were made.
    pub fn set_words(&mut self, text: &str) -> bool {
        self.words = text.to_owned();
        self.move_finished_filters(text).0 > 0
    }

    /// Takes the finished filters out of the words, now that they are chips. True when any went.
    pub fn strip_finished_filters(&mut self) -> bool {
        let (moved, rest) = self.move_finished_filters(&self.words.clone());
        if moved == 0 {
            return false;
        }
        self.words = rest.join(" ");
        true
    }

    /// Makes chips of the finished filters (followed by a space) in `text`; the word still being typed stays. A token
    /// whose quote is still open is still being typed, space or not (0.4.4 made a chip of `type:"wea ` the moment the
    /// space went in). Returns how many were moved and the words left.
    fn move_finished_filters(&mut self, text: &str) -> (usize, Vec<String>) {
        let mut parts = query::tokenize(text);
        let ends_in_space = text.chars().next_back().is_some_and(char::is_whitespace);
        let last_is_open = parts.last().is_some_and(|p| has_open_quote(p));
        let finished = if ends_in_space && !last_is_open { parts.len() } else { parts.len().saturating_sub(1) };
        let mut moved = 0;
        for part in parts.iter_mut().take(finished) {
            let Some(token) = filter_of(part) else { continue };
            self.add_quietly(token);
            part.clear();
            moved += 1;
        }
        parts.retain(|p| !p.is_empty());
        (moved, parts)
    }

    /// Adds the filter `raw` as a chip unless one like it is there. True when it was added.
    pub fn add(&mut self, raw: &str) -> bool {
        match filter_of(raw) {
            Some(token) => self.add_quietly(token),
            None => false,
        }
    }

    /// Adds `raw`, or removes every chip meaning the same when it is there. True when anything changed.
    ///
    /// 0.4.4 removed only the first of them, so a query that came in as `t:fx type:fx` (two chips, two spellings)
    /// still held the filter after the toggle that was meant to clear it.
    pub fn toggle(&mut self, raw: &str) -> bool {
        let Some(token) = filter_of(raw) else { return false };
        if self.chips.iter().any(|c| same_filter(&c.token, &token)) {
            self.chips.retain(|c| !same_filter(&c.token, &token));
            true
        } else {
            self.add_quietly(token)
        }
    }

    /// A chip means the same as `raw`.
    pub fn contains(&self, raw: &str) -> bool {
        filter_of(raw).is_some_and(|token| self.chips.iter().any(|c| same_filter(&c.token, &token)))
    }

    /// Removes the chip at `index`. True when there was one.
    pub fn remove(&mut self, index: usize) -> bool {
        if index >= self.chips.len() {
            return false;
        }
        self.chips.remove(index);
        true
    }

    /// Backspace with nothing typed: the last chip goes (only of `kind`, when given). True when one did.
    pub fn remove_last(&mut self, kind: Option<TokenKind>) -> bool {
        match self.chips.iter().rposition(|c| kind.is_none_or(|k| c.kind() == k)) {
            Some(i) => {
                self.chips.remove(i);
                true
            }
            None => false,
        }
    }

    /// Empties the box. True when it held anything.
    pub fn clear(&mut self) -> bool {
        if self.chips.is_empty() && self.words.is_empty() {
            return false;
        }
        self.chips.clear();
        self.words.clear();
        true
    }

    fn add_quietly(&mut self, token: QueryToken) -> bool {
        if self.chips.iter().any(|c| same_filter(&c.token, &token)) {
            return false;
        }
        self.chips.push(SearchChip::new(token));
        true
    }
}
