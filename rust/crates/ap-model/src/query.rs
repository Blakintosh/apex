//! The asset search (C# `Services/AssetQuery.cs`, the ranking in `MainViewModel` and `MainViewModel.Shell.cs`): the
//! query language, the matcher that runs it over assets, and the orders the Explorer and the search menu list the hits
//! in.
//!
//! ```text
//!   bare words        asset name contains (AND)
//!   type:weapon       asset type (several type: tokens OR); the whole type when quoted or marked exact
//!   gdt:zm_castle     source GDT name (OR); the whole file name when quoted or marked exact
//!   prop:key          has a property whose key contains `key`
//!   prop:key=v        the property equals v; also != > < >= <= ~ (contains)
//!   prop:=v           any property equals v (every operator works without a key)
//!   is:modified       some value differs from its schema default (is:off-default, is:offdefault)
//!   is:changed        edited in this session
//!   is:problems       has validation problems (has:problems)
//! ```
//!
//! Assets are read through [`AssetView`], so this module knows nothing of how the store keeps them. A `prop:` scan
//! asks the asset to walk its `(key, value)` pairs and allocates nothing per property.

use std::collections::HashMap;
use std::ops::ControlFlow;

use ap_gdf::AssetSchema;
use ap_gdf::ci::{cmp_natural_ignore_case, eq_ignore_case, fold, lower_char};

use crate::validate::parse_number;

/// The most rows a Explorer search lists; past it a query is too broad to scan by eye anyway.
pub const FLAT_RESULT_LIMIT: usize = 5000;
/// The most rows the search menu lists.
pub const SEARCH_MENU_LIMIT: usize = 50;
/// The most suggestions a reference field lists for a typed query.
pub const REF_SUGGEST_LIMIT: usize = 50;

// ── Assets ───────────────────────────────────────────────────────────────────────────────────────────────────────

/// What a search reads of an asset. The store's record implements it.
pub trait AssetView {
    /// The asset's name.
    fn name(&self) -> &str;
    /// The asset's type (`weapon`, `xmodel`).
    fn type_name(&self) -> &str;
    /// The GDT the asset lives in, as its relative path (`source_data/zm/zm_weapons.gdt`).
    fn gdt_name(&self) -> &str;
    /// Walks the asset's own `(key, value)` pairs in file order until `visit` breaks. Values are decoded text; a
    /// record that keeps the raw body decodes on the way (ASCII borrows, so no allocation).
    fn props(&self, visit: &mut dyn FnMut(&str, &str) -> ControlFlow<()>);
    /// Walks the values of the asset's installed extensions (its `.gdtx` blocks), which `prop:` also reads.
    fn extension_props(&self, _visit: &mut dyn FnMut(&str, &str) -> ControlFlow<()>) {}
    /// Edited in this session (`is:changed`).
    fn changed_this_session(&self) -> bool;
    /// Has validation problems (`is:problems`). Problems are computed lazily and need the whole index (dangling
    /// references), so the matcher asks last and only of an asset everything else already matched.
    fn has_problems(&self) -> bool;
    /// The asset type's schema, for `is:modified`; `None` when the type has none (nothing is then off-default).
    fn schema(&self) -> Option<&AssetSchema>;
}

// ── Tokens ───────────────────────────────────────────────────────────────────────────────────────────────────────

/// What a token filters on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TokenKind {
    Name,
    Type,
    Gdt,
    Prop,
    Modified,
    Problems,
    Changed,
}

/// A `prop:` operator. Parsed in the order of [`PropOp::ALL`]: the first operator in that list found anywhere in the
/// body wins, so `>=` is not read as `>` then `=`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PropOp {
    /// `prop:key`: the key exists.
    None,
    Ge,
    Le,
    Ne,
    Eq,
    Gt,
    Lt,
    /// `~`: the value contains.
    Contains,
}

impl PropOp {
    const ALL: [PropOp; 7] = [PropOp::Ge, PropOp::Le, PropOp::Ne, PropOp::Eq, PropOp::Gt, PropOp::Lt, PropOp::Contains];

    /// The operator as typed (empty for none).
    pub fn as_str(self) -> &'static str {
        match self {
            PropOp::None => "",
            PropOp::Ge => ">=",
            PropOp::Le => "<=",
            PropOp::Ne => "!=",
            PropOp::Eq => "=",
            PropOp::Gt => ">",
            PropOp::Lt => "<",
            PropOp::Contains => "~",
        }
    }
}

/// One parsed search token, e.g. `type:weapon` or `prop:damage>=100`. `exact` (type: and gdt: only) matches the whole
/// type or GDT name instead of any part of it: set for a quoted value, and by the caller for a value that names a type
/// or GDT that exists, so `type:weapon` is the weapons and not the weapon camos too.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct QueryToken {
    pub kind: TokenKind,
    /// A `prop:` token's key (as typed; empty tests every property).
    pub key: String,
    pub op: PropOp,
    /// Name, type and GDT values are lower-cased; a `prop:` value is as typed.
    pub value: String,
    /// The token as typed, quotes and prefix included.
    pub raw: String,
    pub exact: bool,
}

impl QueryToken {
    fn bare(kind: TokenKind, raw: &str) -> Self {
        QueryToken {
            kind,
            key: String::new(),
            op: PropOp::None,
            value: String::new(),
            raw: raw.to_owned(),
            exact: false,
        }
    }
}

/// `ToLowerInvariant`: each character to its simple lower case.
fn lower_invariant(s: &str) -> String {
    if s.is_ascii() { s.to_ascii_lowercase() } else { s.chars().map(lower_char).collect() }
}

/// A token's quoted text: `"a b"` is `a b` (`closed`). A quote left open (`"a b`) is a value still being typed: it
/// reads as `a b`, not closed.
fn unquote(s: &str) -> (&str, bool) {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        return (&s[1..s.len() - 1], true);
    }
    match s.strip_prefix('"') {
        Some(open) => (open.trim_end(), false),
        None => (s, false),
    }
}

/// The types and GDTs that exist, to mark the `type:` and `gdt:` tokens that name one of them exact (AP-BRW-18): a
/// picked or fully typed name means that one (`type:weapon` is not also the weapon camos), so the counts beside the
/// pickers are what the filter shows. A partial name (`type:weap`) still matches any part.
#[derive(Clone, Default, Debug)]
pub struct Existing {
    types: std::collections::HashSet<String>,
    gdts: std::collections::HashSet<String>,
}

impl Existing {
    /// `types` are the asset types in use; `gdts` the GDTs' relative names (`source_data/zm/zm_weapons.gdt`).
    pub fn new<'a>(types: impl IntoIterator<Item = &'a str>, gdts: impl IntoIterator<Item = &'a str>) -> Self {
        let mut e = Existing::default();
        for t in types {
            e.types.insert(lower_invariant(t));
        }
        for g in gdts {
            e.gdts.insert(lower_invariant(short_gdt(g)));
            e.gdts.insert(lower_invariant(g));
        }
        e
    }

    /// Marks each unmarked `type:` and `gdt:` token whose value names an existing type or GDT.
    pub fn mark(&self, tokens: &mut [QueryToken]) {
        for t in tokens.iter_mut().filter(|t| !t.exact) {
            t.exact = match t.kind {
                TokenKind::Type => self.types.contains(&t.value),
                TokenKind::Gdt => self.gdts.contains(&t.value),
                _ => false,
            };
        }
    }
}

/// Parses a query string into tokens. Unknown prefixes (`foo:bar`) are name words.
pub fn parse(text: &str) -> Vec<QueryToken> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    let mut tokens = Vec::new();
    for raw in tokenize(text) {
        if let Some(token) = parse_filter(&raw) {
            tokens.push(token);
            continue;
        }
        let (word, _) = unquote(&raw);
        tokens.push(QueryToken {
            kind: TokenKind::Name,
            key: String::new(),
            op: PropOp::None,
            value: lower_invariant(word),
            raw,
            exact: false,
        });
    }
    tokens
}

/// The `prefix:value` token `raw` is, if it is one.
fn parse_filter(raw: &str) -> Option<QueryToken> {
    let colon = raw.find(':')?;
    if colon == 0 || colon >= raw.len() - 1 {
        return None;
    }
    let prefix = lower_invariant(&raw[..colon]);
    let quoted = &raw[colon + 1..];
    let (rest, closed) = unquote(quoted);
    let is = |word: &str| eq_ignore_case(rest, word);
    match prefix.as_str() {
        "type" | "t" => {
            Some(QueryToken { value: lower_invariant(rest), exact: closed, ..QueryToken::bare(TokenKind::Type, raw) })
        }
        "gdt" | "g" => {
            Some(QueryToken { value: lower_invariant(rest), exact: closed, ..QueryToken::bare(TokenKind::Gdt, raw) })
        }
        "prop" | "p" => Some(parse_prop(rest, raw)),
        "is" if is("modified") || is("off-default") || is("offdefault") => {
            Some(QueryToken::bare(TokenKind::Modified, raw))
        }
        "is" if is("changed") => Some(QueryToken::bare(TokenKind::Changed, raw)),
        "is" | "has" if is("problems") => Some(QueryToken::bare(TokenKind::Problems, raw)),
        _ => None,
    }
}

fn parse_prop(body: &str, raw: &str) -> QueryToken {
    // No key before the operator ("prop:=1", "prop:~mg42") tests every property: any property = value.
    for op in PropOp::ALL {
        if let Some(i) = body.find(op.as_str()) {
            let value = unquote(&body[i + op.as_str().len()..]).0;
            return QueryToken {
                kind: TokenKind::Prop,
                key: body[..i].to_owned(),
                op,
                value: value.to_owned(),
                raw: raw.to_owned(),
                exact: false,
            };
        }
    }
    QueryToken { key: body.to_owned(), ..QueryToken::bare(TokenKind::Prop, raw) }
}

/// Splits a query string into raw tokens at white space, honouring quoted values with spaces. A quote left open
/// carries the rest of the text in its token (the user is still typing the value), spaces included.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for c in text.chars() {
        if c == '"' {
            in_quotes = !in_quotes;
            current.push(c);
        } else if c.is_whitespace() && !in_quotes {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        } else {
            current.push(c);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// A quote in `text` is still open (an odd number of them).
pub fn has_open_quote(text: &str) -> bool {
    text.bytes().filter(|&b| b == b'"').count() % 2 == 1
}

/// `source_data/zm/zm_weapons.gdt` is `zm_weapons`: the GDT's file name without its folder or extension.
pub fn short_gdt(gdt_name: &str) -> &str {
    let name = gdt_name.rsplit(['/', '\\']).next().unwrap_or(gdt_name);
    match name.len().checked_sub(4) {
        Some(at) if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(".gdt") => &name[..at],
        _ => name,
    }
}

/// `source_data/zm/zm_weapons.gdt` is `source_data/zm`; empty for a GDT at the root.
pub fn gdt_folder(gdt_name: &str) -> &str {
    match gdt_name.rfind(['/', '\\']) {
        Some(slash) if slash > 0 => &gdt_name[..slash],
        _ => "",
    }
}

/// A token reads property values (`prop:`, `is:modified`), which a big install waits out the typing for.
pub fn touches_properties(tokens: &[QueryToken]) -> bool {
    tokens.iter().any(|t| matches!(t.kind, TokenKind::Prop | TokenKind::Modified))
}

/// The first name word: what the Explorer ranks and underlines by, and the search menu ranks by. The other words
/// filter but neither rank nor highlight. Empty with no name word.
pub fn first_name_word(tokens: &[QueryToken]) -> &str {
    tokens.iter().find(|t| t.kind == TokenKind::Name).map_or("", |t| t.value.as_str())
}

// ── Values ───────────────────────────────────────────────────────────────────────────────────────────────────────

/// Two values are the same when they match ignoring case, or are both numbers within 1e-9.
pub fn values_equal(a: &str, b: &str) -> bool {
    if eq_ignore_case(a, b) {
        return true;
    }
    match (parse_number(a), parse_number(b)) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-9,
        _ => false,
    }
}

// ── Case-insensitive substring ──────────────────────────────────────────────────────────────────────────────────

/// A search word prepared once: ASCII words are compared byte by byte against ASCII text; anything else goes through
/// the OrdinalIgnoreCase fold (`ToUpperInvariant` per character), as .NET's `Contains` does.
struct Needle {
    lower: Option<Box<[u8]>>,
    folded: String,
}

impl Needle {
    fn new(text: &str) -> Self {
        let lower = text.is_ascii().then(|| text.to_ascii_lowercase().into_bytes().into_boxed_slice());
        Needle { lower, folded: fold(text) }
    }

    fn is_in(&self, hay: &str) -> bool {
        match &self.lower {
            Some(n) if hay.is_ascii() => contains_ascii(hay.as_bytes(), n),
            _ => fold(hay).contains(&self.folded),
        }
    }
}

/// `hay` contains `needle` (lower-case ASCII), ignoring ASCII case.
fn contains_ascii(hay: &[u8], needle: &[u8]) -> bool {
    let Some((&first, rest)) = needle.split_first() else { return true };
    if hay.len() < needle.len() {
        return false;
    }
    let last = hay.len() - needle.len();
    (0..=last).any(|i| {
        hay[i].to_ascii_lowercase() == first
            && hay[i + 1..i + needle.len()].iter().zip(rest).all(|(h, n)| h.to_ascii_lowercase() == *n)
    })
}

/// `hay` starts with `prefix`, ignoring case (OrdinalIgnoreCase).
fn starts_with_ci(hay: &str, prefix: &str) -> bool {
    if hay.is_ascii() && prefix.is_ascii() {
        return hay.len() >= prefix.len() && hay.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes());
    }
    let mut h = hay.chars();
    prefix.chars().all(|p| h.next().is_some_and(|c| ap_gdf::ci::upper_char(c) == ap_gdf::ci::upper_char(p)))
}

/// Where `needle` first occurs in `hay` ignoring case, as a count of UTF-16 units (a .NET index).
fn index_of_ci(hay: &str, needle: &str) -> Option<usize> {
    if hay.is_ascii() && needle.is_ascii() {
        let n = needle.as_bytes();
        if n.is_empty() {
            return Some(0);
        }
        let h = hay.as_bytes();
        if h.len() < n.len() {
            return None;
        }
        return (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n));
    }
    let h: Vec<char> = hay.chars().map(ap_gdf::ci::upper_char).collect();
    let n: Vec<char> = needle.chars().map(ap_gdf::ci::upper_char).collect();
    if n.is_empty() {
        return Some(0);
    }
    let at = h.windows(n.len()).position(|w| w == n.as_slice())?;
    Some(h[..at].iter().map(|c| c.len_utf16()).sum())
}

/// A string's length in UTF-16 units, the .NET `Length` the ranks compare.
fn len16(s: &str) -> usize {
    if s.is_ascii() { s.len() } else { s.encode_utf16().count() }
}

// ── Matching ─────────────────────────────────────────────────────────────────────────────────────────────────────

/// A `type:` or `gdt:` token ready to test.
struct NameTest {
    needle: Needle,
    value: String,
    exact: bool,
}

impl NameTest {
    fn new(t: &QueryToken) -> Self {
        NameTest { needle: Needle::new(&t.value), value: t.value.clone(), exact: t.exact }
    }
}

/// A `prop:` token with its per-query constants worked out once.
struct PropTest {
    key: Needle,
    op: PropOp,
    value: String,
    value_needle: Needle,
    number: Option<f64>,
}

impl PropTest {
    fn new(t: &QueryToken) -> Self {
        PropTest {
            key: Needle::new(&t.key),
            op: t.op,
            value: t.value.clone(),
            value_needle: Needle::new(&t.value),
            number: parse_number(&t.value),
        }
    }

    /// Some property of the asset (key containing the token's key) holds a value that passes.
    fn matches_pairs(&self, walk: impl FnOnce(&mut dyn FnMut(&str, &str) -> ControlFlow<()>)) -> bool {
        let mut hit = false;
        walk(&mut |key, value| {
            if !self.key.is_in(key) {
                return ControlFlow::Continue(());
            }
            // An existence check needs no value; a matching key is enough.
            if self.op == PropOp::None || self.matches_value(value) {
                hit = true;
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        });
        hit
    }

    fn matches_value(&self, value: &str) -> bool {
        match self.op {
            PropOp::Eq => eq_ignore_case(value, &self.value),
            PropOp::Ne => !eq_ignore_case(value, &self.value),
            PropOp::Contains => self.value_needle.is_in(value),
            op => {
                let (Some(l), Some(r)) = (parse_number(value), self.number) else { return false };
                match op {
                    PropOp::Gt => l > r,
                    PropOp::Lt => l < r,
                    PropOp::Ge => l >= r,
                    PropOp::Le => l <= r,
                    _ => false,
                }
            }
        }
    }
}

/// A schema default with its number read once.
struct DefaultValue {
    text: String,
    number: Option<f64>,
}

impl DefaultValue {
    /// `values_equal(value, default)`.
    fn matches(&self, value: &str) -> bool {
        eq_ignore_case(value, &self.text)
            || matches!((parse_number(value), self.number), (Some(d), Some(n)) if (d - n).abs() < 1e-9)
    }
}

/// A schema's defaults keyed for the `is:modified` scan: found by a lower-cased key on the stack (no string per
/// property), each default's number read once. The answers are `schema.find` plus [`values_equal`].
#[derive(Default)]
struct SchemaDefaults {
    ascii: HashMap<Box<[u8]>, DefaultValue>,
    other: HashMap<String, DefaultValue>,
}

impl SchemaDefaults {
    fn new(schema: &AssetSchema) -> Self {
        let mut d = SchemaDefaults::default();
        for p in &schema.properties {
            let def = DefaultValue { text: p.default.clone(), number: parse_number(&p.default) };
            // The first of two keys that fold alike wins, as `AssetSchema::find` does.
            if p.key.is_ascii() {
                d.ascii.entry(p.key.to_ascii_lowercase().into_bytes().into_boxed_slice()).or_insert(def);
            } else {
                d.other.entry(fold(&p.key)).or_insert(def);
            }
        }
        d
    }

    fn is_off_default(&self, key: &str, value: &str) -> bool {
        let def = if key.is_ascii() && key.len() <= 128 {
            let mut buf = [0u8; 128];
            let k = &mut buf[..key.len()];
            k.copy_from_slice(key.as_bytes());
            k.make_ascii_lowercase();
            self.ascii.get(&*k)
        } else if key.is_ascii() {
            self.ascii.get(key.to_ascii_lowercase().as_bytes())
        } else {
            self.other.get(&fold(key))
        };
        def.is_some_and(|d| !d.matches(value))
    }
}

/// A query compiled for one batch. The per-token work (lower-cased keys, numeric operands, the schema defaults) is
/// done once, and tokens are tried cheapest first: name, `is:changed`, type, GDT from memory, then the property tokens
/// that read the asset's values, then `is:problems` — so `type:weapon prop:damage>100` never reads a non-weapon.
/// Every token is a plain AND (`type:` and `gdt:` are OR groups), so the order cannot change the result.
///
/// Not thread-safe to share: it remembers the last type, GDT and schema it saw. Build one per scanning thread.
pub struct Matcher {
    names: Vec<Needle>,
    types: Vec<NameTest>,
    gdts: Vec<NameTest>,
    props: Vec<PropTest>,
    modified: bool,
    changed: bool,
    problems: bool,
    last_type: Option<(String, bool)>,
    last_gdt: Option<(String, bool)>,
    defaults: HashMap<String, Option<SchemaDefaults>>,
    last_defaults: Option<String>,
}

impl Matcher {
    /// Compiles `tokens`.
    pub fn new(tokens: &[QueryToken]) -> Self {
        let mut m = Matcher {
            names: Vec::new(),
            types: Vec::new(),
            gdts: Vec::new(),
            props: Vec::new(),
            modified: false,
            changed: false,
            problems: false,
            last_type: None,
            last_gdt: None,
            defaults: HashMap::new(),
            last_defaults: None,
        };
        for t in tokens {
            match t.kind {
                TokenKind::Name => m.names.push(Needle::new(&t.value)),
                TokenKind::Type => m.types.push(NameTest::new(t)),
                TokenKind::Gdt => m.gdts.push(NameTest::new(t)),
                TokenKind::Changed => m.changed = true,
                TokenKind::Prop => m.props.push(PropTest::new(t)),
                TokenKind::Modified => m.modified = true,
                TokenKind::Problems => m.problems = true,
            }
        }
        m
    }

    /// Some token has to read property values.
    pub fn touches_properties(&self) -> bool {
        !self.props.is_empty() || self.modified
    }

    /// The asset passes every token.
    pub fn matches<A: AssetView + ?Sized>(&mut self, asset: &A) -> bool {
        if !self.names.iter().all(|n| n.is_in(asset.name())) {
            return false;
        }
        if self.changed && !asset.changed_this_session() {
            return false;
        }
        if !self.types.is_empty() {
            let ty = asset.type_name();
            let hit = match &self.last_type {
                Some((t, hit)) if t == ty => *hit,
                _ => {
                    let hit = self.types.iter().any(|t| type_matches(t, ty));
                    self.last_type = Some((ty.to_owned(), hit));
                    hit
                }
            };
            if !hit {
                return false;
            }
        }
        if !self.gdts.is_empty() {
            let gdt = asset.gdt_name();
            let hit = match &self.last_gdt {
                Some((g, hit)) if g == gdt => *hit,
                _ => {
                    let hit = self.gdts.iter().any(|t| gdt_matches(t, gdt));
                    self.last_gdt = Some((gdt.to_owned(), hit));
                    hit
                }
            };
            if !hit {
                return false;
            }
        }
        for p in &self.props {
            if !(p.matches_pairs(|v| asset.props(v)) || p.matches_pairs(|v| asset.extension_props(v))) {
                return false;
            }
        }
        if self.modified && !self.is_modified(asset) {
            return false;
        }
        !self.problems || asset.has_problems()
    }

    /// Any value of the asset deviates from its schema default.
    fn is_modified<A: AssetView + ?Sized>(&mut self, asset: &A) -> bool {
        let ty = asset.type_name();
        if self.last_defaults.as_deref() != Some(ty) {
            if !self.defaults.contains_key(ty) {
                let d = asset.schema().map(SchemaDefaults::new);
                self.defaults.insert(ty.to_owned(), d);
            }
            self.last_defaults = Some(ty.to_owned());
        }
        let Some(Some(defaults)) = self.defaults.get(ty) else { return false };
        let mut off = false;
        asset.props(&mut |key, value| {
            if defaults.is_off_default(key, value) {
                off = true;
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        });
        off
    }
}

fn type_matches(t: &NameTest, ty: &str) -> bool {
    if t.exact { eq_ignore_case(ty, &t.value) } else { t.needle.is_in(ty) }
}

/// An exact `gdt:` names the file (`zm_weapons`) or its whole path (`source_data/zm_weapons.gdt`), so two GDTs
/// sharing a short name stay distinct; a partial `gdt:` matches only the GDT's file name (without folder or `.gdt`).
fn gdt_matches(t: &NameTest, gdt: &str) -> bool {
    if t.exact {
        eq_ignore_case(short_gdt(gdt), &t.value) || eq_ignore_case(gdt, &t.value)
    } else {
        t.needle.is_in(short_gdt(gdt))
    }
}

/// Whether `asset` passes `tokens` (all of them; none passes everything). Compile with [`Matcher`] for a loop.
pub fn matches<A: AssetView + ?Sized>(asset: &A, tokens: &[QueryToken]) -> bool {
    tokens.is_empty() || Matcher::new(tokens).matches(asset)
}

/// The assets that pass `tokens`, in order.
pub fn match_all<'a, A: AssetView>(assets: &'a [A], tokens: &[QueryToken]) -> Vec<&'a A> {
    let mut m = Matcher::new(tokens);
    assets.iter().filter(|a| m.matches(*a)).collect()
}

// ── Ranking ──────────────────────────────────────────────────────────────────────────────────────────────────────

/// How a name ranks against a query in the search menu and reference suggestions: 0 exact, 1 starts with, 2 contains,
/// and its length (shorter first). `None` when it does not contain the query.
pub fn name_rank(name: &str, query: &str) -> Option<(u8, usize)> {
    let at = index_of_ci(name, query)?;
    Some((rank_at(at, len16(name), len16(query)), len16(name)))
}

/// [`name_rank`]'s rank for a name already found to contain the query at `at`.
fn rank_at(at: usize, name_len: usize, query_len: usize) -> u8 {
    match (at, name_len == query_len) {
        (0, true) => 0,
        (0, false) => 1,
        _ => 2,
    }
}

/// Keeps the best `limit` assets by [`name_rank`] (then length, then name) without sorting every match.
pub struct TopAssets<'a, A> {
    query: String,
    limit: usize,
    best: Vec<(u8, usize, &'a A)>,
}

impl<'a, A: AssetView> TopAssets<'a, A> {
    pub fn new(query: &str, limit: usize) -> Self {
        TopAssets { query: query.to_owned(), limit, best: Vec::with_capacity(limit + 1) }
    }

    /// Offers an asset; it is kept when its name contains the query and it is among the best so far.
    pub fn offer(&mut self, asset: &'a A) {
        if let Some((rank, len)) = name_rank(asset.name(), &self.query) {
            self.offer_ranked(asset, rank, len);
        }
    }

    fn offer_ranked(&mut self, asset: &'a A, rank: u8, len: usize) {
        let item = (rank, len, asset);
        if self.best.len() == self.limit && compare(&item, &self.best[self.best.len() - 1]).is_ge() {
            return;
        }
        // List<T>.BinarySearch: where a tie lands is the search's, so equal names keep the C#'s order.
        let (mut lo, mut hi) = (0usize, self.best.len() as isize - 1);
        let mut at = None;
        while lo as isize <= hi {
            let mid = lo + ((hi as usize - lo) >> 1);
            match compare(&self.best[mid], &item) {
                std::cmp::Ordering::Equal => {
                    at = Some(mid);
                    break;
                }
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid as isize - 1,
            }
        }
        self.best.insert(at.unwrap_or(lo), item);
        if self.best.len() > self.limit {
            self.best.pop();
        }
    }

    /// The kept assets, best first.
    pub fn into_result(self) -> Vec<&'a A> {
        self.best.into_iter().map(|b| b.2).collect()
    }
}

fn compare<A: AssetView>(x: &(u8, usize, &A), y: &(u8, usize, &A)) -> std::cmp::Ordering {
    x.0.cmp(&y.0).then(x.1.cmp(&y.1)).then_with(|| cmp_natural_ignore_case(x.2.name(), y.2.name()))
}

/// The search menu's rows: the best [`SEARCH_MENU_LIMIT`] of `hits` by rank against `query` (the first name word),
/// with how many matched in all.
pub fn menu_top<'a, A: AssetView>(hits: &[Vec<&'a A>], query: &str) -> (Vec<&'a A>, usize) {
    let mut top: TopAssets<'a, A> = TopAssets::new(query, SEARCH_MENU_LIMIT);
    let mut total = 0;
    for group in hits {
        total += group.len();
        for &a in group {
            top.offer(a);
        }
    }
    (top.into_result(), total)
}

/// "1 result" / "1,234 results": the search menu's count.
pub fn menu_count_text(total: usize) -> String {
    if total == 1 { "1 result".to_owned() } else { format!("{} results", group_thousands(total)) }
}

/// The best [`REF_SUGGEST_LIMIT`] assets for a reference field's typed `query`: exact, starts with, contains; shorter,
/// then by name. With nothing typed the field lists every asset of the type by name (the caller's catalog, which this
/// does not sort).
pub fn suggest_refs<'a, A: AssetView>(of_type: &'a [A], query: &str) -> Vec<&'a A> {
    let mut top = TopAssets::new(query, REF_SUGGEST_LIMIT);
    for a in of_type {
        top.offer(a);
    }
    top.into_result()
}

/// `1234567` as `1,234,567` (`{n:N0}`).
pub fn group_thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// ── The Explorer's flat list ─────────────────────────────────────────────────────────────────────────────────────

/// The Explorer's answer to a free-text query: the first rows in search rank, and the note when there were more.
pub struct Ranked<'a, A> {
    /// The rows, at most [`FLAT_RESULT_LIMIT`].
    pub rows: Vec<&'a A>,
    /// How many hits the shown facet holds (all of them with none picked).
    pub shown: usize,
    /// "Showing the first 5,000 of N. Refine the search to see the rest." when rows were cut, else empty.
    pub note: String,
}

/// The first `limit` of the hits (only of type `facet`, when set) in search rank: names starting with `query` first,
/// then shorter names, then by name (ignoring case), ties in hit order. `groups` are the hit lists in the order the
/// scan produced them (one per GDT). The first two keys are small integers, so a counting pass finds the
/// (prefix, length) bucket the limit falls in and only the hits up to that bucket are sorted, never every hit.
pub fn top_ranked<'a, A: AssetView>(
    groups: &[Vec<&'a A>],
    facet: Option<&str>,
    query: &str,
    limit: usize,
) -> Vec<&'a A> {
    let shown = |a: &A| facet.is_none_or(|f| eq_ignore_case(a.type_name(), f));
    let max_len = groups.iter().flat_map(|g| g.iter()).map(|a| len16(a.name())).max().unwrap_or(0);
    let bucket = |name: &str| (if starts_with_ci(name, query) { 0 } else { max_len + 1 }) + len16(name);

    let mut counts = vec![0usize; 2 * (max_len + 1)];
    for a in groups.iter().flat_map(|g| g.iter()).filter(|a| shown(a)) {
        counts[bucket(a.name())] += 1;
    }
    let mut cutoff = counts.len() - 1;
    let mut taken = 0;
    for (b, n) in counts.iter().enumerate() {
        taken += n;
        if taken >= limit {
            cutoff = b;
            break;
        }
    }

    let mut picked: Vec<(&'a A, usize, usize)> = Vec::new();
    for (order, a) in groups.iter().flat_map(|g| g.iter()).filter(|a| shown(a)).enumerate() {
        let b = bucket(a.name());
        if b <= cutoff {
            picked.push((*a, b, order));
        }
    }
    picked.sort_by(|x, y| x.1.cmp(&y.1).then_with(|| cmp_natural_ignore_case(x.0.name(), y.0.name())).then(x.2.cmp(&y.2)));
    picked.into_iter().take(limit).map(|p| p.0).collect()
}

/// The Explorer's list for `query` over the hits of a scan: rows, how many the facet holds, and the cut-off note.
pub fn rank_results<'a, A: AssetView>(groups: &[Vec<&'a A>], facet: Option<&str>, query: &str) -> Ranked<'a, A> {
    let total: usize = groups.iter().map(|g| g.len()).sum();
    let in_facet = match facet {
        None => total,
        Some(f) => groups.iter().flat_map(|g| g.iter()).filter(|a| eq_ignore_case(a.type_name(), f)).count(),
    };
    let rows = top_ranked(groups, facet, query, FLAT_RESULT_LIMIT);
    let note = if !rows.is_empty() && in_facet > FLAT_RESULT_LIMIT {
        format!(
            "Showing the first {} of {}. Refine the search to see the rest.",
            group_thousands(FLAT_RESULT_LIMIT),
            group_thousands(in_facet)
        )
    } else {
        String::new()
    };
    Ranked { rows, shown: in_facet, note }
}

// ── Type facets ──────────────────────────────────────────────────────────────────────────────────────────────────

/// A type chip above the Explorer's results: "All 12" or "weapon 8".
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Facet {
    pub label: String,
    /// The type it narrows to; `None` for "All".
    pub type_name: Option<String>,
    pub active: bool,
}

/// How many hits each type has, most first, ties by type name (ordinal).
pub fn type_counts<A: AssetView>(groups: &[Vec<&A>]) -> Vec<(String, usize)> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for a in groups.iter().flat_map(|g| g.iter()) {
        *counts.entry(a.type_name()).or_insert(0) += 1;
    }
    sort_counts(counts.into_iter().map(|(t, n)| (t.to_owned(), n)).collect())
}

/// Orders type counts as the facets list them: count descending, then type name ordinal.
pub fn sort_counts(mut counts: Vec<(String, usize)>) -> Vec<(String, usize)> {
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    counts
}

/// The facet that applies: `selected` while some type of that name has hits, else none (the facet clears itself when
/// the query no longer finds that type).
pub fn effective_facet<'s>(by_type: &[(String, usize)], selected: Option<&'s str>) -> Option<&'s str> {
    selected.filter(|f| by_type.iter().any(|(t, _)| eq_ignore_case(t, f)))
}

/// The facet row: "All N" then each type with its count, only when more than one type has hits ("All 3 · weapon 3"
/// says nothing the list does not).
pub fn build_facets(by_type: &[(String, usize)], selected: Option<&str>) -> Vec<Facet> {
    if by_type.len() <= 1 {
        return Vec::new();
    }
    let total: usize = by_type.iter().map(|(_, n)| n).sum();
    let mut facets =
        vec![Facet { label: format!("All {}", group_thousands(total)), type_name: None, active: selected.is_none() }];
    for (t, n) in by_type {
        facets.push(Facet {
            label: format!("{t} {}", group_thousands(*n)),
            type_name: Some(t.clone()),
            active: selected.is_some_and(|s| eq_ignore_case(t, s)),
        });
    }
    facets
}

/// Which facets one line of `room` characters holds ("All 38 · weapon 3 · +4"): "All" and the picked one always, the
/// rest in order while they fit, and how many are left behind the "+N" button. Indexes into `facets`, ascending.
pub fn fit_facets(facets: &[Facet], room: usize) -> (Vec<usize>, usize) {
    // A chip is its label and its padding; the "+N" button keeps its place at the end.
    let width = |f: &Facet| f.label.chars().count() + 3;
    let more = 5;
    let mut shown: Vec<usize> = Vec::new();
    let mut used = more;
    for (i, f) in facets.iter().enumerate() {
        if i == 0 || f.active {
            shown.push(i);
            used += width(f);
        }
    }
    for (i, f) in facets.iter().enumerate() {
        if shown.contains(&i) {
            continue;
        }
        if used + width(f) > room {
            break;
        }
        used += width(f);
        shown.push(i);
    }
    shown.sort_unstable();
    let hidden = facets.len().saturating_sub(shown.len());
    (shown, hidden)
}
