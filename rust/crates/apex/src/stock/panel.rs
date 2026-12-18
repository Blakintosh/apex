//! What a stock tab shows besides its fields (AP-LIB-08..10, AP-LIB-12): the breadcrumb, the info line, the banner, the
//! Uses list and what the empty form says. Built from the origin the workbench has read so far, so the same function
//! draws the tab while it is still reading, when it failed and when it is whole. Pure.

use ap_model::record::{RecordId, Values};
use ap_stock::types::{bare_name, display_type, kind_of_engine};
use ap_stock::{StockClass, StockDb, StockDepNode, StockDeps, StockDescription, StockHeader, StockOrigin};

/// The tooltip on every row of a stock asset, and the reason an edit is refused.
pub const READ_ONLY_REASON: &str = "Read-only: this asset ships with Black Ops III. Create a local copy to edit it.";

/// The most assets the Uses list shows.
pub const USES_MAX: usize = 200;

/// Where a Uses row leads.
#[derive(Clone, Debug, PartialEq)]
pub enum UseTarget {
    /// The map already has its own copy: that is the asset to open.
    Local(RecordId),
    Stock { engine_type: String, name: String, zones: Vec<String> },
}

/// One asset a stock asset references directly.
#[derive(Clone, Debug, PartialEq)]
pub struct UseItem {
    pub name: String,
    /// "xmodel", "material"...: the kind the row's detail says.
    pub kind: String,
    /// The zone it ships in, or "shipped".
    pub zone: String,
    pub target: UseTarget,
}

/// The stock tab's extras, handed to its editor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StockPanel {
    /// "zm_levelcommon.ff": the breadcrumb's middle.
    pub zone_file: String,
    pub kind: String,
    pub info: String,
    pub banner: String,
    /// Dragon carries stock assets here: Use in map is the primary action and Create local copy the second.
    pub use_ok: bool,
    /// Why not, once the helper answered; the line under the banner.
    pub use_note: String,
    /// What the form says while it has no rows.
    pub empty_text: String,
    pub uses: Vec<UseItem>,
    /// What the Uses list says when it is empty and why (no map to read against, still reading, failed).
    pub uses_note: String,
}

/// The panel for what has been read of `origin`. `db` is the index (for the always-loaded zones); `uses` the list
/// worked out from its dependencies.
pub fn build_panel(origin: &StockOrigin, db: Option<&StockDb>, use_ok: bool, use_note: &str, uses: Vec<UseItem>) -> StockPanel {
    let header = StockHeader::build(origin, db, use_ok);
    let uses_note = if origin.deps_loading {
        "Reading what this uses…".to_owned()
    } else {
        origin.deps_note.clone()
    };
    StockPanel {
        zone_file: header.zone_file(),
        kind: header.kind.clone(),
        info: header.info,
        banner: header.banner,
        use_ok,
        use_note: use_note.to_owned(),
        empty_text: empty_text(origin),
        uses,
        uses_note,
    }
}

/// What the form of a stock tab says while it has no rows (AP-LIB-09).
pub fn empty_text(origin: &StockOrigin) -> String {
    if !origin.problem.is_empty() {
        return format!("Apex couldn't read this asset from the game's files: {}", origin.problem);
    }
    if origin.loading {
        return "Reading the asset from the game's files…".to_owned();
    }
    if let Some(description) = &origin.description
        && !description.supported
        && let Some(note) = description.note.as_deref().filter(|n| !n.is_empty())
    {
        let mut chars = note.chars();
        let first: String = chars.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
        return format!("Apex doesn't show this type's fields yet. {first}{}.", chars.as_str());
    }
    "No properties to show for this asset.".to_owned()
}

/// The deffile type a described asset's fields belong to ("bulletweapon.gdf" is `bulletweapon`); None when unknown.
pub fn type_of(description: &StockDescription) -> Option<String> {
    let gdf = description.gdf.trim();
    if gdf.is_empty() {
        return None;
    }
    let name = gdf.rsplit(['/', '\\']).next().unwrap_or(gdf);
    Some(name.rsplit_once('.').map_or(name, |(stem, _)| stem).to_owned())
}

/// The fields as a record's values, in the order the helper sent them.
pub fn values_of(description: &StockDescription) -> Values {
    description.fields.iter().map(|(k, v)| (k.as_str(), v.clone())).collect()
}

fn uses_order(kind: &str) -> u8 {
    match kind {
        "xmodel" => 0,
        "material" => 1,
        "image" => 2,
        "weapon" => 3,
        "attachmentunique" => 4,
        "xanim" => 8,
        _ => 5,
    }
}

/// The Uses list: what the root references directly (the helper's walk, the root's edges), nearest the top: models,
/// materials, images, weapons... then by name. A dependency the map already defines locally opens that asset.
pub fn uses_of(deps: &StockDeps, local: impl Fn(&str, &str) -> Option<RecordId>) -> Vec<UseItem> {
    let Some(root) = deps.root_node() else { return Vec::new() };
    let direct: Vec<i32> = root.refs.iter().map(|r| r.id).collect();
    let mut nodes: Vec<&StockDepNode> =
        deps.nodes.iter().filter(|n| n.id != deps.root && direct.contains(&n.id) && n.class != StockClass::Embedded).collect();
    nodes.sort_by(|a, b| {
        uses_order(&a.kind())
            .cmp(&uses_order(&b.kind()))
            .then_with(|| a.name.to_uppercase().cmp(&b.name.to_uppercase()))
    });
    nodes
        .into_iter()
        .take(USES_MAX)
        .map(|n| {
            let local_id = (n.class == StockClass::Local)
                .then(|| local(&kind_of_engine(&n.type_), bare_name(&n.type_, &n.name)))
                .flatten();
            UseItem {
                name: n.name.clone(),
                kind: display_type(&n.type_),
                zone: if n.zone.is_empty() { "shipped".to_owned() } else { n.zone.clone() },
                target: match local_id {
                    Some(id) => UseTarget::Local(id),
                    None => UseTarget::Stock { engine_type: n.type_.clone(), name: n.name.clone(), zones: n.zones.clone() },
                },
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn deps() -> StockDeps {
        StockDeps::parse(&json!({
            "root": 1,
            "nodes": [
                {"id": 1, "type": "WEAPON", "name": "ar_standard", "class": "copy", "zone": "z", "refs": [{"id": 2, "how": "a"}, {"id": 3, "how": "b"}, {"id": 4, "how": "c"}, {"id": 6, "how": "d"}]},
                {"id": 2, "type": "XMODEL", "name": "viewmodel", "class": "copy", "zone": "zm_a", "zones": ["zm_a"]},
                {"id": 3, "type": "MATERIAL", "name": "mc/gun_mat", "class": "local"},
                {"id": 4, "type": "IMAGE", "name": "b_img", "class": "use_shipped"},
                {"id": 5, "type": "IMAGE", "name": "not_direct", "class": "copy"},
                {"id": 6, "type": "XMODELMESH", "name": "mesh", "class": "embedded"}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn ap_lib_08_the_uses_list_is_the_roots_direct_edges_models_first_and_a_local_copy_opens_itself() {
        let uses = uses_of(&deps(), |kind, name| (kind == "material" && name == "gun_mat").then(|| RecordId::from_index(7)));
        let names: Vec<_> = uses.iter().map(|u| (u.name.as_str(), u.kind.as_str(), u.zone.as_str())).collect();
        assert_eq!(names, [("viewmodel", "xmodel", "zm_a"), ("mc/gun_mat", "material", "shipped"), ("b_img", "image", "shipped")]);
        assert_eq!(uses[1].target, UseTarget::Local(RecordId::from_index(7)));
        assert!(matches!(&uses[0].target, UseTarget::Stock { engine_type, .. } if engine_type == "XMODEL"));
    }

    #[test]
    fn ap_lib_09_the_empty_form_says_what_is_going_on() {
        let mut origin = StockOrigin::new("WEAPON", "ar", vec!["z".into()]);
        assert_eq!(empty_text(&origin), "Reading the asset from the game's files…");
        origin.loading = false;
        assert_eq!(empty_text(&origin), "No properties to show for this asset.");
        origin.problem = "The stock helper isn't installed.".into();
        assert_eq!(empty_text(&origin), "Apex couldn't read this asset from the game's files: The stock helper isn't installed.");
        origin.problem.clear();
        origin.description = Some(
            StockDescription::parse(&json!({"type": "FX", "name": "x", "supported": false, "note": "effects have no editable fields"})).unwrap(),
        );
        assert_eq!(empty_text(&origin), "Apex doesn't show this type's fields yet. Effects have no editable fields.");
    }

    #[test]
    fn ap_lib_08_a_description_gives_the_deffile_type_and_the_values() {
        let d = StockDescription::parse(&json!({"type": "WEAPON", "name": "ar", "gdf": "bulletweapon.gdf", "fields": [{"key": "damage", "value": 50}, {"key": "fireType", "value": "Full Auto"}]})).unwrap();
        assert_eq!(type_of(&d).as_deref(), Some("bulletweapon"));
        let values = values_of(&d);
        assert_eq!(values.get("DAMAGE").map(String::as_str), Some("50"));
        assert_eq!(values.get("firetype").map(String::as_str), Some("Full Auto"));
        let none = StockDescription::parse(&json!({"type": "FX", "name": "x"})).unwrap();
        assert_eq!(type_of(&none), None);
    }

    #[test]
    fn ap_lib_10_the_panel_carries_the_header_words_and_the_uses_note() {
        let mut origin = StockOrigin::new("WEAPON", "ar", vec!["zm_a".into()]);
        origin.loading = false;
        origin.deps_loading = true;
        let panel = build_panel(&origin, None, false, "", Vec::new());
        assert_eq!(panel.zone_file, "zm_a.ff");
        assert_eq!(panel.kind, "weapon");
        assert!(panel.info.starts_with("Only shipped in zm_a.ff"));
        assert!(panel.banner.contains("Create a local copy"));
        assert_eq!(panel.uses_note, "Reading what this uses…");
    }
}
