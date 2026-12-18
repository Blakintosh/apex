//! What the Preview can show for the active tab (C# `MainViewModel.RefreshPreviewSubjects`, AP-PREV-01, AP-PREV-51):
//! "This asset" first when the asset draws itself, then the renderable assets it references, ordered by key
//! (viewModel, gunModel, worldModel, model, xmodel, material, image, then the rest), each target once, at most 12.

use ap_gdf::PropertyKind;
use ap_model::record::RecordId;
use ap_model::store::AssetStore;

/// What a preview of an asset draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Model,
    Material,
    Anim,
    /// An image asset, drawn flat with its channel modes (AP-PREV-09).
    Image,
    /// A weapon's recoil preview, while an extension with a preview module is on for it (AP-PREV-03).
    Weapon,
}

/// The preview `type_name` gets, or `None`: xmodels and xanims only with the install (AP-PREV-01).
pub fn kind_of(type_name: &str, has_install: bool) -> Option<Kind> {
    match type_name.to_ascii_lowercase().as_str() {
        "image" => Some(Kind::Image),
        "material" => Some(Kind::Material),
        "xmodel" if has_install => Some(Kind::Model),
        "xanim" if has_install => Some(Kind::Anim),
        _ => None,
    }
}

/// One choice in the subject picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject {
    /// "This asset", or the referencing property's label.
    pub label: String,
    pub record: RecordId,
    /// The asset's name (the menu's mono detail).
    pub name: String,
}

const PREFERENCE: [&str; 7] = ["viewModel", "gunModel", "worldModel", "model", "xmodel", "material", "image"];
const LIMIT: usize = 12;

fn rank(key: &str) -> usize {
    PREFERENCE.iter().position(|k| k.eq_ignore_ascii_case(key)).unwrap_or(PREFERENCE.len())
}

/// The subjects of `tab`; `own` is what the tab's asset previews as itself (its type's preview, a weapon's recoil
/// preview, a stock asset's), or `None`.
#[cfg(test)]
pub fn subjects(store: &AssetStore, tab: RecordId, has_install: bool, own: Option<Kind>) -> Vec<Subject> {
    subjects_hiding(store, tab, has_install, own, &|_| false)
}

/// [`subjects`] over the open document: a field the type's deffile hides for the asset's current values is left out
/// (AP-PREV-51, C# `!r.IsRuleHidden`), however it is filled.
pub fn subjects_in(doc: &crate::document::Document, tab: RecordId, has_install: bool, own: Option<Kind>) -> Vec<Subject> {
    let store = &doc.store;
    let rec = store.record(tab);
    let overlay = store.schema(rec.type_name()).and_then(|schema| {
        if !doc.runtime.has(rec.type_name()) {
            return None;
        }
        let mut seed = ap_gdf::CiMap::new();
        for (k, v) in store.effective_values(tab).iter() {
            seed.insert(k, v.clone());
        }
        doc.runtime.evaluate_overlay(rec.type_name(), rec.name(), &std::sync::Arc::new(seed), schema, false)
    });
    subjects_hiding(store, tab, has_install, own, &|key| overlay.as_ref().and_then(|o| o.rules.get(key)).is_some_and(|r| !r.visible))
}

fn subjects_hiding(store: &AssetStore, tab: RecordId, has_install: bool, own: Option<Kind>, rule_hidden: &dyn Fn(&str) -> bool) -> Vec<Subject> {
    let rec = store.record(tab);
    let mut out = Vec::new();
    if own.is_some() {
        out.push(Subject { label: "This asset".into(), record: tab, name: rec.name().to_owned() });
    }
    let Some(schema) = store.schema(rec.type_name()) else { return out };
    let mut refs: Vec<(usize, usize, &str, &str, String)> = schema
        .properties
        .iter()
        .enumerate()
        .filter(|(_, p)| !rule_hidden(&p.key))
        .filter(|(_, p)| p.kind == PropertyKind::AssetRef && matches!(p.ref_type.to_ascii_lowercase().as_str(), "image" | "material" | "xmodel" | "xanim"))
        .filter_map(|(i, p)| {
            let value = store.value(tab, &p.key).map(str::to_owned).or_else(|| store.inherited_value(tab, &p.key).map(str::to_owned))?;
            let value = value.trim().to_owned();
            (!value.is_empty()).then(|| (rank(&p.key), i, p.label.as_str(), p.ref_type.as_str(), value))
        })
        .collect();
    refs.sort_by_key(|r| (r.0, r.1));
    for (_, _, label, ref_type, value) in refs {
        if out.len() >= LIMIT {
            break;
        }
        let Some(target) = store.find_typed(ref_type, &value) else { continue };
        if target == tab || out.iter().any(|s| s.record == target) {
            continue;
        }
        if kind_of(store.record(target).type_name(), has_install).is_none() {
            continue;
        }
        out.push(Subject { label: label.to_owned(), record: target, name: store.record(target).name().to_owned() });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prev_01_what_previews_by_type() {
        assert_eq!(kind_of("material", false), Some(Kind::Material));
        assert_eq!(kind_of("image", false), Some(Kind::Image));
        assert_eq!(kind_of("XModel", true), Some(Kind::Model));
        assert_eq!(kind_of("xmodel", false), None);
        assert_eq!(kind_of("xanim", true), Some(Kind::Anim));
        assert_eq!(kind_of("bulletweapon", true), None);
    }

    use crate::test_assets::{id, root, store};

    fn names(s: &[Subject]) -> Vec<String> {
        s.iter().map(|s| format!("{}={}", s.label, s.name)).collect()
    }

    /// A weapon type whose references are every renderable kind, in an order that isn't the preference.
    fn gun_store(blocks: &[String]) -> AssetStore {
        let mut s = store(blocks, &[]);
        let mut props = Vec::new();
        for (key, label, ty) in [("fxRef", "Effect", "fx"), ("image", "Image", "image"), ("material", "Material", "material"), ("model", "Model", "xmodel"), ("viewModel", "View model", "xmodel"), ("gunModel", "Gun model", "xmodel")] {
            let mut p = crate::test_assets::prop(key, label, PropertyKind::AssetRef, "");
            p.ref_type = ty.into();
            props.push(p);
        }
        s.set_schema(std::sync::Arc::new(ap_gdf::AssetSchema::new("bulletweapon", "bulletweapon.gdf", props)));
        s
    }

    #[test]
    fn ap_prev_51_this_asset_first_then_references_by_key_each_target_once() {
        let blocks = [
            root("gun", "bulletweapon", &[("fxRef", "fx1"), ("image", "img"), ("material", "mat"), ("model", "world"), ("viewModel", "vm"), ("gunModel", "vm")]),
            root("vm", "xmodel", &[]),
            root("world", "xmodel", &[]),
            root("mat", "material", &[]),
            root("img", "image", &[]),
        ];
        let s = gun_store(&blocks);
        let gun = id(&s, "gun");
        // Not renderable on its own: no "This asset".
        assert_eq!(names(&subjects(&s, gun, true, None)), ["View model=vm", "Model=world", "Material=mat", "Image=img"]);
        assert_eq!(names(&subjects(&s, gun, true, Some(Kind::Weapon)))[0], "This asset=gun");
        // Models and anims need the install.
        assert_eq!(names(&subjects(&s, gun, false, None)), ["Material=mat", "Image=img"]);
    }

    #[test]
    fn ap_prev_51_a_field_the_rules_hide_is_left_out_and_there_are_at_most_twelve() {
        let hidden = |k: &str| k.eq_ignore_ascii_case("viewModel");
        let blocks = [
            root("gun", "bulletweapon", &[("viewModel", "vm"), ("model", "world")]),
            root("vm", "xmodel", &[]),
            root("world", "xmodel", &[]),
        ];
        let s = gun_store(&blocks);
        let gun = id(&s, "gun");
        assert_eq!(names(&subjects_hiding(&s, gun, true, None, &hidden)), ["Model=world"]);
        assert_eq!(names(&subjects_hiding(&s, gun, true, None, &|_| false)), ["View model=vm", "Model=world"]);

        let mut many = vec![root("big", "bulletweapon", &[])];
        let mut props = Vec::new();
        for i in 0..20 {
            many.push(root(&format!("m{i}"), "xmodel", &[]));
            let mut p = crate::test_assets::prop(&format!("ref{i}"), &format!("Ref {i}"), PropertyKind::AssetRef, "");
            p.ref_type = "xmodel".into();
            props.push(p);
        }
        let mut s = store(&many, &[]);
        s.set_schema(std::sync::Arc::new(ap_gdf::AssetSchema::new("bulletweapon", "bulletweapon.gdf", props)));
        let big = id(&s, "big");
        for i in 0..20 {
            s.set_value(big, &format!("ref{i}"), Some(&format!("m{i}")), false, ap_model::record::Timestamp(i as u64 + 1));
        }
        assert_eq!(subjects(&s, big, true, Some(Kind::Weapon)).len(), 12, "This asset and eleven references");
    }

    #[test]
    fn ap_prev_51_references_rank_by_key() {
        let mut keys = vec!["image", "fxRef", "gunModel", "viewModel", "material"];
        keys.sort_by_key(|k| rank(k));
        assert_eq!(keys, ["viewModel", "gunModel", "material", "image", "fxRef"]);
    }
}
