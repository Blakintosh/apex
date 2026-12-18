//! The words above a stock asset's fields: where it ships, how widely, and what its dependencies come to (AP-LIB-10,
//! C# `StockHeader`).

use crate::db::{AlwaysLoaded, StockDb};
use crate::models::StockClass;
use crate::origin::StockOrigin;
use crate::types::{self, n0};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockHeader {
    /// The zone the breadcrumb names ("zm_levelcommon"); the zone file is `zone + ".ff"`.
    pub zone: String,
    /// The type in the breadcrumb ("weapon").
    pub kind: String,
    /// "Shipped in 15 zones · always loaded in zombies maps (zm_levelcommon) · 161 dependencies".
    pub info: String,
    /// The line in the banner under the title.
    pub banner: String,
    /// A map loads a zone that defines it: the asset can be used by name without copying it.
    pub always_loaded: bool,
}

impl StockHeader {
    pub fn zone_file(&self) -> String {
        if self.zone.is_empty() { String::new() } else { format!("{}.ff", self.zone) }
    }

    /// `use_directly`: Dragon carries stock assets for this install (the helper's `use_directly` verdict): a map can
    /// name any of them. `db` None (or one that can't be read) means no zone is known to be always loaded.
    pub fn build(origin: &StockOrigin, db: Option<&StockDb>, use_directly: bool) -> Self {
        let mut zones: Vec<&str> = origin.zones.iter().map(String::as_str).filter(|z| !starts_with_ignore_case(z, "en_")).collect();
        if zones.is_empty() {
            zones = origin.zones.iter().map(String::as_str).collect();
        }
        let always = always_loaded_of(db, &zones);
        let kind = origin.kind();
        let noun = types::noun(&kind);
        let mut parts: Vec<String> = vec![if zones.len() == 1 {
            format!("Only shipped in {}.ff", zones[0])
        } else {
            format!("Shipped in {} zones", n0(zones.len()))
        }];
        if !always.is_empty() {
            let mut ordered = always.clone();
            // core_* first, then by name ignoring case; a stable sort keeps the rest in hit order
            ordered.sort_by_key(|z| (u8::from(!starts_with_ignore_case(z, "core_")), z.to_uppercase()));
            let mut modes: Vec<&str> = Vec::new();
            for mode in ordered.iter().map(|z| mode_words(z)) {
                if !modes.contains(&mode) {
                    modes.push(mode);
                }
            }
            // "every map" already says all of them: no mode to name beside it.
            let place = if modes.contains(&"every") { "every map".to_owned() } else { format!("{} maps", modes.join(" and ")) };
            let named = ordered.iter().take(2).copied().collect::<Vec<_>>().join(", ")
                + &if ordered.len() > 2 { format!(" +{}", ordered.len() - 2) } else { String::new() };
            parts.push(format!("always loaded in {place} ({named})"));
        }
        if let Some(deps) = &origin.deps {
            let count = deps.nodes.iter().filter(|n| n.id != deps.root && n.class != StockClass::Embedded).count();
            parts.push(if count == 1 { "1 dependency".to_owned() } else { format!("{} dependencies", n0(count)) });
        }
        let banner = if !always.is_empty() {
            format!("You can use this {noun} in your map without copying it. To change it, create a local copy. Your copy goes in one of your GDTs and takes precedence over the stock one.")
        } else if use_directly {
            format!("Use this {noun} in your map by name: Dragon takes it from the game's files when you build, with everything it needs. To change it, create a local copy. Your copy goes in one of your GDTs and takes precedence over the stock one.")
        } else {
            let file = zones.first().map_or_else(|| "a zone".to_owned(), |z| format!("{z}.ff"));
            format!("This {noun} ships only in {file}, which maps don't load on their own, so a map that uses it needs its own copy. Create a local copy to put it in one of your GDTs.")
        };
        Self {
            zone: zones.first().map(|z| (*z).to_owned()).unwrap_or_default(),
            kind,
            info: parts.join(" · "),
            banner,
            always_loaded: !always.is_empty() || use_directly,
        }
    }
}

fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// The zones among `zones` that every map of their mode loads; none when the index can't be read.
fn always_loaded_of<'a>(db: Option<&StockDb>, zones: &[&'a str]) -> Vec<&'a str> {
    let Some(db) = db else {
        return Vec::new();
    };
    let Ok(set): Result<AlwaysLoaded, _> = db.always_loaded_zones() else {
        return Vec::new();
    };
    zones.iter().copied().filter(|z| set.contains(z)).collect()
}

fn mode_words(zone: &str) -> &'static str {
    if starts_with_ignore_case(zone, "zm_") {
        "zombies"
    } else if starts_with_ignore_case(zone, "mp_") {
        "multiplayer"
    } else if starts_with_ignore_case(zone, "cp_") {
        "campaign"
    } else {
        "every"
    }
}
