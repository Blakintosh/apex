//! What the Explorer's Filters popover lists (AP-BRW-25): every asset type and every GDT, busiest first, each ticked
//! while its chip is in the search box. The lists are plain data so the popover only draws them.

use std::collections::{HashMap, HashSet};

use ap_model::chips::QueryChips;
use ap_model::query::{self, TokenKind};
use ap_model::store::AssetStore;
use titanium::prelude::Kind;

/// The popover shows this many GDTs at once; typing in its box finds the rest.
pub const GDT_LIMIT: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeOption {
    pub label: String,
    pub count: usize,
    /// The chip it adds: `type:weapon`.
    pub token: String,
    pub(super) value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdtOption {
    /// The file's name without folder or `.gdt`.
    pub label: String,
    /// The folder, dim after the name.
    pub folder: String,
    /// The full relative name, for the tooltip and for finding a GDT by any part of its path.
    pub tip: String,
    pub count: usize,
    /// The chip it adds: `gdt:zm_weapons`, or the path when another GDT shares the short name; quoted around a space.
    pub token: String,
    pub(super) value: String,
}

/// Every type and GDT of the install.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub types: Vec<TypeOption>,
    pub gdts: Vec<GdtOption>,
}

/// The lists for `store`: most assets first, then by name (the order every type picker uses).
pub fn options_of(store: &AssetStore) -> Options {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (_, rec) in store.records() {
        *counts.entry(rec.type_name()).or_insert(0) += 1;
    }
    let mut types: Vec<TypeOption> = counts
        .into_iter()
        .map(|(t, count)| TypeOption {
            label: t.to_owned(),
            count,
            token: format!("type:{t}"),
            value: t.to_ascii_lowercase(),
        })
        .collect();
    types.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.label.cmp(&b.label)));

    // A GDT's chip is its short name unless another GDT shares it, when only the path says which.
    let mut short_counts: HashMap<String, usize> = HashMap::new();
    for (_, g) in store.gdts().filter(|(_, g)| g.is_live()) {
        *short_counts.entry(query::short_gdt(g.name()).to_ascii_lowercase()).or_insert(0) += 1;
    }
    let mut gdts: Vec<GdtOption> = store
        .gdts()
        .filter(|(_, g)| g.is_live())
        .map(|(_, g)| {
            let short = query::short_gdt(g.name());
            let value = if short_counts.get(&short.to_ascii_lowercase()).copied().unwrap_or(0) > 1 { g.name() } else { short };
            let value = if value.contains(' ') { format!("\"{value}\"") } else { value.to_owned() };
            GdtOption {
                label: short.to_owned(),
                folder: query::gdt_folder(g.name()).to_owned(),
                tip: g.name().to_owned(),
                count: g.assets().len(),
                value: value.trim_matches('"').to_ascii_lowercase(),
                token: format!("gdt:{value}"),
            }
        })
        .collect();
    gdts.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| ap_gdf::ci::cmp_ignore_case(&a.tip, &b.tip)));
    Options { types, gdts }
}

/// One line of the popover's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Heading(&'static str),
    Option {
        label: String,
        glyph: &'static str,
        kind: Option<Kind>,
        folder: String,
        tip: String,
        count: usize,
        token: String,
        on: bool,
    },
    Note(String),
}

/// The lines for what is typed in the popover's box: the types whose name has it, then the GDTs whose path has it
/// (ticked ones first, at most [`GDT_LIMIT`], with a line saying so when there are more).
pub fn lines(options: &Options, typed: &str, chips: &QueryChips) -> Vec<Line> {
    let typed = typed.trim();
    let needle = typed.to_ascii_lowercase();
    let chip_values = |kind: TokenKind| -> HashSet<String> {
        chips.chips().iter().filter(|c| c.kind() == kind).map(|c| c.token.value.to_ascii_lowercase()).collect()
    };
    let on_types = chip_values(TokenKind::Type);
    let on_gdts = chip_values(TokenKind::Gdt);

    let types: Vec<&TypeOption> =
        options.types.iter().filter(|t| needle.is_empty() || t.label.to_ascii_lowercase().contains(&needle)).collect();
    let matching: Vec<&GdtOption> =
        options.gdts.iter().filter(|g| needle.is_empty() || g.tip.to_ascii_lowercase().contains(&needle)).collect();
    let (ticked, rest): (Vec<&GdtOption>, Vec<&GdtOption>) = matching.iter().partition(|g| on_gdts.contains(&g.value));
    let gdts: Vec<&GdtOption> = ticked.into_iter().chain(rest).take(GDT_LIMIT).collect();

    let mut lines = Vec::with_capacity(types.len() + gdts.len() + 3);
    if !types.is_empty() {
        lines.push(Line::Heading("Type"));
        for t in types {
            lines.push(Line::Option {
                label: t.label.clone(),
                glyph: super::glyph_of(&t.label),
                kind: super::kind_of(&t.label),
                folder: String::new(),
                tip: t.label.clone(),
                count: t.count,
                token: t.token.clone(),
                on: on_types.contains(&t.value),
            });
        }
    }
    if !gdts.is_empty() {
        lines.push(Line::Heading("GDT"));
        for g in &gdts {
            lines.push(Line::Option {
                label: g.label.clone(),
                glyph: "▣",
                kind: None,
                folder: g.folder.clone(),
                tip: g.tip.clone(),
                count: g.count,
                token: g.token.clone(),
                on: on_gdts.contains(&g.value),
            });
        }
    }
    if matching.len() > gdts.len() {
        lines.push(Line::Note(format!(
            "{} of {} GDTs. Type more of a name to find the rest.",
            gdts.len(),
            query::group_thousands(matching.len())
        )));
    }
    if lines.is_empty() {
        lines.push(Line::Note(format!("No type or GDT has '{typed}' in its name.")));
    }
    lines
}
