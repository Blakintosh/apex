//! Resolving a derived asset's type (C# `GdtLoader.ResolveParents`, AP-DATA-12). A `"name" [ "parent" ]` asset has
//! no type of its own; it takes the type of the root at the top of its parent chain, looked up by name across every
//! loaded file. Pure: callers pass the assets in load order.

use std::collections::HashMap;

use crate::index::{Header, IndexedAsset};
use crate::parse::fold_key;

/// The type given to a derived asset whose chain can't be followed to a root.
pub const UNKNOWN_TYPE: &str = "unknown";

/// How many links of a chain are followed before giving up and calling it a cycle. The walk examines chain
/// positions 0 to 63 (the asset itself is position 0), so a root up to 63 parents away resolves and one 64 away
/// does not.
pub const MAX_DEPTH: usize = 64;

/// One asset as the resolver sees it: its name and whether it is a root (`Header::Type`) or derived
/// (`Header::Parent`).
#[derive(Clone, Copy, Debug)]
pub struct Link<'a> {
    pub name: &'a str,
    pub kind: &'a Header,
}

impl<'a> Link<'a> {
    pub fn of(asset: &'a IndexedAsset) -> Link<'a> {
        Link { name: &asset.name, kind: &asset.kind }
    }
}

/// The type of every asset, in the order given. A root's type is its own. A derived asset's is its root
/// ancestor's, with parents found by name ignoring case. The first asset with a name, in the order given, is the one
/// a parent reference reaches (so the caller's order is the load priority). A missing parent, a parent that is the
/// asset itself, a cycle, or a chain longer than `MAX_DEPTH` gives `UNKNOWN_TYPE`.
///
/// C# quirk kept: only the walk's current asset is compared with its parent, so a *second* asset named like its own
/// parent is not a self-reference; it follows the parent to the first asset of that name.
pub fn resolve_types<'a>(assets: &[Link<'a>]) -> Vec<&'a str> {
    let mut first_by_name: HashMap<String, usize> = HashMap::with_capacity(assets.len());
    for (i, a) in assets.iter().enumerate() {
        first_by_name.entry(fold_key(a.name).into_owned()).or_insert(i);
    }
    (0..assets.len()).map(|i| resolve_one(assets, &first_by_name, i)).collect()
}

/// `resolve_types` over indexed assets, concatenated across files in load order.
pub fn resolve_indexed(assets: &[IndexedAsset]) -> Vec<&str> {
    let links: Vec<Link<'_>> = assets.iter().map(Link::of).collect();
    resolve_types(&links)
}

fn resolve_one<'a>(assets: &[Link<'a>], first_by_name: &HashMap<String, usize>, start: usize) -> &'a str {
    let mut cur = start;
    for _ in 0..MAX_DEPTH {
        match assets[cur].kind {
            Header::Type(t) => return t.as_str(),
            Header::Parent(p) => match first_by_name.get(fold_key(p).as_ref()) {
                Some(&next) if next != cur => cur = next,
                _ => return UNKNOWN_TYPE,
            },
        }
    }
    UNKNOWN_TYPE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str, ty: &str) -> (String, Header) {
        (name.to_string(), Header::Type(ty.to_string()))
    }

    fn child(name: &str, parent: &str) -> (String, Header) {
        (name.to_string(), Header::Parent(parent.to_string()))
    }

    fn types(assets: &[(String, Header)]) -> Vec<String> {
        let links: Vec<Link<'_>> = assets.iter().map(|(n, h)| Link { name: n, kind: h }).collect();
        resolve_types(&links).into_iter().map(str::to_string).collect()
    }

    #[test]
    fn ap_data_12_a_root_keeps_its_own_type() {
        assert_eq!(types(&[root("a", "weapon")]), vec!["weapon"]);
    }

    #[test]
    fn ap_data_12_a_derived_asset_takes_its_roots_type() {
        let t = types(&[child("c", "b"), child("b", "a"), root("a", "material")]);
        assert_eq!(t, vec!["material", "material", "material"]);
    }

    #[test]
    fn ap_data_12_parent_names_match_ignoring_case() {
        assert_eq!(types(&[child("c", "ROOT"), root("root", "xmodel")]), vec!["xmodel", "xmodel"]);
    }

    #[test]
    fn ap_data_12_a_missing_parent_is_unknown() {
        assert_eq!(types(&[child("c", "nope"), root("a", "weapon")]), vec!["unknown", "weapon"]);
    }

    #[test]
    fn ap_data_12_a_self_reference_is_unknown() {
        assert_eq!(types(&[child("a", "a")]), vec!["unknown"]);
    }

    #[test]
    fn ap_data_12_a_cycle_is_unknown() {
        let t = types(&[child("a", "b"), child("b", "c"), child("c", "a"), child("d", "a")]);
        assert_eq!(t, vec!["unknown"; 4]);
    }

    #[test]
    fn ap_data_12_the_first_asset_with_a_name_wins() {
        // Load order: the first "base" is a material, the second a weapon; children reach the first.
        let t = types(&[root("base", "material"), root("BASE", "weapon"), child("c", "base")]);
        assert_eq!(t, vec!["material", "weapon", "material"]);
        // A derived first "base" that dead-ends hides a later root of the same name.
        let t = types(&[child("c", "base"), child("base", "gone"), root("base", "weapon")]);
        assert_eq!(t, vec!["unknown", "unknown", "weapon"]);
    }

    #[test]
    fn ap_data_12_a_duplicate_named_like_its_parent_follows_the_first() {
        let t = types(&[root("a", "weapon"), child("a", "a")]);
        assert_eq!(t, vec!["weapon", "weapon"]);
    }

    /// c0 -> c1 -> ... -> c<hops-1> -> root `c<hops>`, so c0 is `hops` parents from the root.
    fn chain(hops: usize) -> Vec<(String, Header)> {
        let mut v: Vec<(String, Header)> = (0..hops).map(|i| child(&format!("c{i}"), &format!("c{}", i + 1))).collect();
        v.push(root(&format!("c{hops}"), "weapon"));
        v
    }

    #[test]
    fn ap_data_12_a_chain_resolves_up_to_63_parents() {
        assert_eq!(types(&chain(63))[0], "weapon");
    }

    #[test]
    fn ap_data_12_a_chain_of_64_parents_is_unknown() {
        let t = types(&chain(64));
        assert_eq!(t[0], "unknown");
        assert_eq!(t[1], "weapon"); // one hop shorter
    }

    #[test]
    fn ap_data_12_a_chain_of_65_parents_is_unknown() {
        let t = types(&chain(65));
        assert_eq!(t[0], "unknown");
        assert_eq!(t[2], "weapon");
    }

    #[test]
    fn an_empty_parent_name_is_unknown() {
        assert_eq!(types(&[child("c", "")]), vec!["unknown"]);
    }
}
