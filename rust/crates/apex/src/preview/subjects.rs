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
pub fn subjects(store: &AssetStore, tab: RecordId, has_install: bool, own: Option<Kind>) -> Vec<Subject> {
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

    #[test]
    fn ap_prev_51_references_rank_by_key() {
        let mut keys = vec!["image", "fxRef", "gunModel", "viewModel", "material"];
        keys.sort_by_key(|k| rank(k));
        assert_eq!(keys, ["viewModel", "gunModel", "material", "image", "fxRef"]);
    }
}
