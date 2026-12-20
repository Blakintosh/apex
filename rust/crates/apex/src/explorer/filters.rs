//! The Filters box under the asset list, as APE has it (AP-BRW-25): four rows (Name, Types, GDTs, Values), each a
//! text box that can be switched off without losing what it holds. The rows that are on apply together, as you type.
//!
//! This is the box's data: how the rows read as one search, how a row's list ticks an item in and out of its box, and
//! what the Types and GDTs lists offer. The lists are plain data so the box only draws them.

use std::collections::{HashMap, HashSet};

use ap_model::query::{self, TokenKind};
use ap_model::store::AssetStore;

/// The GDTs list shows this many at once; typing in its box finds the rest.
pub const GDT_LIMIT: usize = 40;

/// The comparisons a Values condition may use, the longer first so `>=` is not read as `>` then `=`.
pub const PROP_OPS: [&str; 7] = ["=", "!=", ">", ">=", "<", "<=", "~"];
const OPS_LONGEST_FIRST: [&str; 7] = [">=", "<=", "!=", "=", ">", "<", "~"];

/// A row of the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Name,
    Types,
    Gdts,
    Values,
}

impl Row {
    pub const ALL: [Row; 4] = [Row::Name, Row::Types, Row::Gdts, Row::Values];

    pub fn index(self) -> usize {
        self as usize
    }

    /// The row's label, as APE words it.
    pub fn label(self) -> &'static str {
        match self {
            Row::Name => "Name",
            Row::Types => "Types",
            Row::Gdts => "GDTs",
            Row::Values => "Values",
        }
    }

    /// What the row's empty box says.
    pub fn placeholder(self) -> &'static str {
        match self {
            Row::Name => "Part of a name",
            Row::Types => "Any type",
            Row::Gdts => "Any GDT",
            Row::Values => "key=value",
        }
    }
}

/// What the four boxes hold, which rows are on, and the filters set from elsewhere (Show changed assets, the status
/// bar's problems count), which have no row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    pub name: String,
    pub types: String,
    pub gdts: String,
    pub values: String,
    pub only: Vec<String>,
}

/// The items of a Types or GDTs box: names apart by commas or spaces; a name with a space in it is quoted.
pub fn items(text: &str) -> Vec<String> {
    query::tokenize(&text.replace(',', " ")).into_iter().map(|t| t.trim_matches('"').to_owned()).filter(|t| !t.is_empty()).collect()
}

/// The conditions of the Values box: apart by commas (a value may hold spaces).
pub fn conditions(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|c| !c.is_empty()).map(str::to_owned).collect()
}

fn quoted(item: &str) -> String {
    if item.contains(' ') { format!("\"{item}\"") } else { item.to_owned() }
}

/// One condition as the search reads it: `damage>=100` is `prop:damage>=100`, a bare `damage` asks for the key, and a
/// value with a space in it is quoted.
pub fn condition_token(condition: &str) -> String {
    let c = condition.trim();
    let found = OPS_LONGEST_FIRST.iter().filter_map(|op| c.find(op).map(|at| (at, *op))).min_by_key(|(at, op)| (*at, usize::MAX - op.len()));
    match found {
        Some((at, op)) => {
            let (key, value) = (c[..at].trim(), c[at + op.len()..].trim());
            prop_token(key, op, value).unwrap_or_else(|| format!("prop:{key}"))
        }
        None => format!("prop:{c}"),
    }
}

/// A key, a comparison and a value as one `prop:` token; nothing for an empty key and value.
pub fn prop_token(key: &str, op: &str, value: &str) -> Option<String> {
    let (key, value) = (key.trim(), value.trim());
    if key.is_empty() && value.is_empty() {
        return None;
    }
    let value = if value.contains(' ') && !value.starts_with('"') { format!("\"{value}\"") } else { value.to_owned() };
    Some(if value.is_empty() { format!("prop:{key}") } else { format!("prop:{key}{op}{value}") })
}

/// A key, a comparison and a value as the Values box writes a condition: `damage>=100`.
pub fn condition_text(key: &str, op: &str, value: &str) -> Option<String> {
    let (key, value) = (key.trim(), value.trim());
    if key.is_empty() && value.is_empty() {
        return None;
    }
    Some(if value.is_empty() { key.to_owned() } else { format!("{key}{op}{value}") })
}

/// Whether a value can be written in the Values box: the box parts its conditions at commas.
pub fn fits_values_box(value: &str) -> bool {
    !value.contains(',')
}

/// The rows as one search (the rows that are on, joined: every one of them has to hold). A name is words that the
/// asset's name contains; several types, or several GDTs, mean any of them; every Values condition has to hold.
pub fn compose(f: &Fields, on: [bool; 4]) -> String {
    let mut parts: Vec<String> = Vec::new();
    if on[Row::Name.index()] {
        // A name is only ever a name: a colon in it is not a filter (`type:` typed here finds nothing by that name).
        parts.extend(query::tokenize(&f.name).into_iter().map(|w| w.replace(':', " ")).filter(|w| !w.trim().is_empty()));
    }
    if on[Row::Types.index()] {
        parts.extend(items(&f.types).iter().map(|t| format!("type:{}", quoted(t))));
    }
    if on[Row::Gdts.index()] {
        parts.extend(items(&f.gdts).iter().map(|g| format!("gdt:{}", quoted(g))));
    }
    if on[Row::Values.index()] {
        parts.extend(conditions(&f.values).iter().map(|c| condition_token(c)));
    }
    parts.extend(f.only.iter().cloned());
    parts.join(" ")
}

/// A search as the rows hold it (Show changed assets, a saved search): its name words, types, GDTs and conditions each
/// to their box, and the rest (`is:changed`, `is:problems`) kept beside them.
pub fn split(text: &str) -> Fields {
    let mut f = Fields::default();
    let (mut names, mut types, mut gdts, mut values) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for t in query::parse(text) {
        let body = t.raw.split_once(':').map_or(t.raw.as_str(), |(_, b)| b).trim_matches('"').to_owned();
        match t.kind {
            TokenKind::Name => names.push(t.raw.clone()),
            TokenKind::Type => types.push(quoted(&body)),
            TokenKind::Gdt => gdts.push(quoted(&body)),
            TokenKind::Prop => values.push(t.raw.split_once(':').map_or(String::new(), |(_, b)| b.to_owned())),
            TokenKind::Modified | TokenKind::Changed | TokenKind::Problems => f.only.push(t.raw.clone()),
        }
    }
    f.name = names.join(" ");
    f.types = types.join(", ");
    f.gdts = gdts.join(", ");
    f.values = values.join(", ");
    f
}

/// The box's text with `item` ticked in, or out when it was there.
pub fn toggle_item(text: &str, item: &str) -> String {
    let item = item.trim_matches('"');
    let mut all = items(text);
    match all.iter().position(|i| i.eq_ignore_ascii_case(item)) {
        Some(at) => {
            all.remove(at);
        }
        None => all.push(item.to_owned()),
    }
    all.iter().map(|i| quoted(i)).collect::<Vec<_>>().join(", ")
}

/// The Values box's text without condition `index`.
pub fn remove_condition(text: &str, index: usize) -> String {
    let mut all = conditions(text);
    if index < all.len() {
        all.remove(index);
    }
    all.join(", ")
}

/// The Values box's text with `condition` added (once).
pub fn add_condition(text: &str, condition: &str) -> String {
    let mut all = conditions(text);
    if !all.iter().any(|c| c.eq_ignore_ascii_case(condition)) {
        all.push(condition.to_owned());
    }
    all.join(", ")
}

/// What a filter set from elsewhere says in the box's header: "Only changed".
pub fn only_label(raw: &str) -> String {
    match query::parse(raw).first().map(|t| t.kind) {
        Some(TokenKind::Changed) => "Only changed".to_owned(),
        Some(TokenKind::Problems) => "Only with problems".to_owned(),
        Some(TokenKind::Modified) => "Only off-default".to_owned(),
        // A condition the Values box cannot hold (Find assets with this value, on a colour): "Only tint=1,0,0".
        Some(TokenKind::Prop) => format!("Only {}", raw.split_once(':').map_or(raw, |(_, condition)| condition)),
        _ => raw.to_owned(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeOption {
    pub label: String,
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdtOption {
    /// The file's name without folder or `.gdt`.
    pub label: String,
    /// The folder, dim after the name.
    pub folder: String,
    /// The full relative name, for the tooltip.
    pub tip: String,
    pub count: usize,
    /// What the GDTs box holds for it: `zm_weapons`, or the path when another GDT shares the short name.
    pub item: String,
}

/// Every type and GDT of the install.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub types: Vec<TypeOption>,
    pub gdts: Vec<GdtOption>,
}

/// The lists for `store`, each by name as APE lists them.
pub fn options_of(store: &AssetStore) -> Options {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (_, rec) in store.records() {
        *counts.entry(rec.type_name()).or_insert(0) += 1;
    }
    let mut types: Vec<TypeOption> = counts.into_iter().map(|(t, count)| TypeOption { label: t.to_owned(), count }).collect();
    types.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(&a.label, &b.label));

    // A GDT's item is its short name unless another GDT shares it, when only the path says which.
    let mut short_counts: HashMap<String, usize> = HashMap::new();
    for (_, g) in store.gdts().filter(|(_, g)| g.is_live()) {
        *short_counts.entry(query::short_gdt(g.name()).to_ascii_lowercase()).or_insert(0) += 1;
    }
    let mut gdts: Vec<GdtOption> = store
        .gdts()
        .filter(|(_, g)| g.is_live())
        .map(|(_, g)| {
            let short = query::short_gdt(g.name());
            let item = if short_counts.get(&short.to_ascii_lowercase()).copied().unwrap_or(0) > 1 { g.name() } else { short };
            GdtOption {
                label: short.to_owned(),
                folder: query::gdt_folder(g.name()).to_owned(),
                tip: g.name().to_owned(),
                count: g.assets().len(),
                item: item.to_owned(),
            }
        })
        .collect();
    gdts.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(&a.tip, &b.tip));
    Options { types, gdts }
}

/// One line of a row's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Option {
        label: String,
        folder: String,
        tip: String,
        count: usize,
        /// What ticking it puts in the row's box.
        item: String,
        on: bool,
    },
    Note(String),
}

/// The Types list for what is typed in its find box: the types whose name has it, by name, each ticked while the
/// Types box names it.
pub fn type_lines(options: &Options, typed: &str, box_text: &str) -> Vec<Line> {
    let typed = typed.trim();
    let needle = typed.to_ascii_lowercase();
    let ticked: HashSet<String> = items(box_text).into_iter().map(|i| i.to_ascii_lowercase()).collect();
    let mut lines: Vec<Line> = options
        .types
        .iter()
        .filter(|t| needle.is_empty() || t.label.to_ascii_lowercase().contains(&needle))
        .map(|t| Line::Option {
            label: t.label.clone(),
            folder: String::new(),
            tip: t.label.clone(),
            count: t.count,
            item: t.label.clone(),
            on: ticked.contains(&t.label.to_ascii_lowercase()),
        })
        .collect();
    if lines.is_empty() {
        lines.push(Line::Note(format!("No type has '{typed}' in its name.")));
    }
    lines
}

/// The GDTs list for what is typed in its find box: the GDTs whose name has it (ticked ones first, at most
/// [`GDT_LIMIT`], with a line saying so when there are more).
pub fn gdt_lines(options: &Options, typed: &str, box_text: &str) -> Vec<Line> {
    let typed = typed.trim();
    let needle = typed.to_ascii_lowercase();
    let ticked: HashSet<String> = items(box_text).into_iter().map(|i| i.to_ascii_lowercase()).collect();
    let matching: Vec<&GdtOption> = options.gdts.iter().filter(|g| needle.is_empty() || g.label.to_ascii_lowercase().contains(&needle)).collect();
    let (on, off): (Vec<&GdtOption>, Vec<&GdtOption>) = matching.iter().partition(|g| ticked.contains(&g.item.to_ascii_lowercase()));
    let shown: Vec<&GdtOption> = on.into_iter().chain(off).take(GDT_LIMIT).collect();
    let mut lines: Vec<Line> = shown
        .iter()
        .map(|g| Line::Option {
            label: g.label.clone(),
            folder: g.folder.clone(),
            tip: g.tip.clone(),
            count: g.count,
            item: g.item.clone(),
            on: ticked.contains(&g.item.to_ascii_lowercase()),
        })
        .collect();
    if matching.len() > shown.len() {
        lines.push(Line::Note(format!(
            "{} of {} GDTs. Type more of a name to find the rest.",
            shown.len(),
            query::group_thousands(matching.len())
        )));
    }
    if lines.is_empty() {
        lines.push(Line::Note(format!("No GDT has '{typed}' in its name.")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_brw_25_a_propertys_value_reads_as_one_condition_whatever_it_holds() {
        // Find assets with this value: the token is one `prop:` condition, and it goes back into the Values box as
        // the condition a person would type.
        let token = prop_token("nocastshadow", "=", "1").unwrap();
        assert_eq!(token, "prop:nocastshadow=1");
        assert_eq!(split(&token).values, "nocastshadow=1");
        assert_eq!(compose(&split(&token), [true; 4]), token);
        // A value with a space in it is quoted, and still one condition.
        let token = prop_token("displayName", "=", "AN 94").unwrap();
        let tokens = query::parse(&token);
        assert_eq!((tokens.len(), tokens[0].kind), (1, TokenKind::Prop));
        assert_eq!(compose(&split(&token), [true; 4]), token);
        // A value with commas in it cannot sit in the Values box, which parts its conditions there.
        assert!(fits_values_box("1") && !fits_values_box("1,0.5,0"));
        let token = prop_token("tint", "=", "1, 0.5, 0").unwrap();
        let tokens = query::parse(&token);
        assert_eq!((tokens.len(), tokens[0].kind), (1, TokenKind::Prop));
    }

    const ALL_ON: [bool; 4] = [true; 4];

    fn fields(name: &str, types: &str, gdts: &str, values: &str) -> Fields {
        Fields { name: name.into(), types: types.into(), gdts: gdts.into(), values: values.into(), only: Vec::new() }
    }

    #[test]
    fn ap_brw_25_the_rows_that_are_on_apply_together() {
        let f = fields("ak47 fire", "xanim", "ar_ak47_h1", "looping=1");
        assert_eq!(compose(&f, ALL_ON), "ak47 fire type:xanim gdt:ar_ak47_h1 prop:looping=1");
        // A row switched off keeps its text and filters nothing.
        assert_eq!(compose(&f, [true, false, true, false]), "ak47 fire gdt:ar_ak47_h1");
        assert_eq!(compose(&f, [false; 4]), "");
        assert_eq!(compose(&Fields::default(), ALL_ON), "");
    }

    #[test]
    fn ap_brw_25_several_types_or_gdts_are_apart_by_commas_or_spaces() {
        let f = fields("", "xanim, xmodel material", "\"my gdt\", zm_weapons", "");
        assert_eq!(compose(&f, ALL_ON), "type:xanim type:xmodel type:material gdt:\"my gdt\" gdt:zm_weapons");
        assert_eq!(items("a,, b  c"), ["a", "b", "c"]);
    }

    #[test]
    fn ap_brw_25_a_name_is_only_ever_a_name() {
        // What made a chip in the old search box is plain text here.
        let f = fields("type:weapon", "", "", "");
        let composed = compose(&f, ALL_ON);
        assert!(query::parse(&composed).iter().all(|t| t.kind == TokenKind::Name), "{composed}");
    }

    #[test]
    fn ap_brw_25_values_are_conditions_apart_by_commas() {
        assert_eq!(condition_token("nocastshadow=1"), "prop:nocastshadow=1");
        assert_eq!(condition_token("damage >= 100"), "prop:damage>=100");
        assert_eq!(condition_token("damage!=0"), "prop:damage!=0");
        assert_eq!(condition_token("displayName~Kap 40"), "prop:displayName~\"Kap 40\"");
        assert_eq!(condition_token("damage"), "prop:damage");
        assert_eq!(condition_token("=5"), "prop:=5");
        let f = fields("", "", "", "damage>=100, looping=1");
        assert_eq!(compose(&f, ALL_ON), "prop:damage>=100 prop:looping=1");
        assert_eq!(condition_text("damage", ">=", "100").as_deref(), Some("damage>=100"));
        assert_eq!(condition_text("damage", "=", "").as_deref(), Some("damage"));
        assert_eq!(condition_text(" ", "=", " "), None);
        assert_eq!(add_condition("a=1", "b>2"), "a=1, b>2");
        assert_eq!(add_condition("a=1", "A=1"), "a=1");
        assert_eq!(remove_condition("a=1, b>2, c", 1), "a=1, c");
    }

    #[test]
    fn ap_brw_25_a_list_ticks_an_item_in_and_out_of_its_box() {
        assert_eq!(toggle_item("", "xanim"), "xanim");
        assert_eq!(toggle_item("xanim", "xmodel"), "xanim, xmodel");
        assert_eq!(toggle_item("xanim, xmodel", "XANIM"), "xmodel");
        assert_eq!(toggle_item("", "my gdt"), "\"my gdt\"");
    }

    #[test]
    fn ap_cmd_45_a_search_from_elsewhere_lands_in_the_rows() {
        let f = split("ak47 type:xanim gdt:\"my gdt\" prop:looping=1 is:changed");
        assert_eq!((f.name.as_str(), f.types.as_str(), f.gdts.as_str(), f.values.as_str()), ("ak47", "xanim", "\"my gdt\"", "looping=1"));
        assert_eq!(f.only, ["is:changed"]);
        // And reads back as the same search.
        assert_eq!(compose(&f, ALL_ON), "ak47 type:xanim gdt:\"my gdt\" prop:looping=1 is:changed");
        assert_eq!(only_label("is:changed"), "Only changed");
        assert_eq!(only_label("is:problems"), "Only with problems");
        assert_eq!(only_label("is:off-default"), "Only off-default");
        assert_eq!(only_label("prop:tint=1,0.5,0"), "Only tint=1,0.5,0");
    }

    #[test]
    fn ap_brw_25_the_lists_are_by_name_and_say_when_nothing_matches() {
        let options = Options {
            types: vec![TypeOption { label: "material".into(), count: 3 }, TypeOption { label: "xanim".into(), count: 9 }],
            gdts: vec![
                GdtOption { label: "a".into(), folder: "source_data/wpn_t8".into(), tip: "source_data/wpn_t8/a.gdt".into(), count: 1, item: "a".into() },
                GdtOption { label: "wpn_ar_an94".into(), folder: "source_data/weapons".into(), tip: "source_data/weapons/wpn_ar_an94.gdt".into(), count: 2, item: "wpn_ar_an94".into() },
            ],
        };
        let lines = type_lines(&options, "", "xanim");
        assert_eq!(lines.len(), 2);
        assert!(matches!(&lines[1], Line::Option { label, on: true, .. } if label == "xanim"));
        assert!(matches!(&lines[0], Line::Option { on: false, .. }));
        assert_eq!(type_lines(&options, "zz", ""), [Line::Note("No type has 'zz' in its name.".into())]);
        assert_eq!(gdt_lines(&options, "zz", ""), [Line::Note("No GDT has 'zz' in its name.".into())]);
        assert_eq!(gdt_lines(&options, "wpn_t8", ""), [Line::Note("No GDT has 'wpn_t8' in its name.".into())]);
        assert_eq!(gdt_lines(&options, "wpn_", "").len(), 1);
        assert!(matches!(&gdt_lines(&options, "wpn_", "")[0], Line::Option { label, .. } if label == "wpn_ar_an94"));
        assert!(matches!(&gdt_lines(&options, "", "A")[0], Line::Option { on: true, .. }));
    }
}
