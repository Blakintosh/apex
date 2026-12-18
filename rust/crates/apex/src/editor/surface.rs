//! The Surface filter, pure: a material's look on one screen. Off by default and offered only for a material that has
//! such properties, it narrows whatever the view lists (All, Set, Changed, Problems, Overrides) to the rows that make
//! up its surface: texture maps, tints, normals, gloss, specular, occlusion, detail and UV tiling. It filters the same
//! deck by property key, so every row keeps its live editor, its marks and its undo.

use ap_gdf::PropertyDef;

use super::form::Form;

/// The chip's name in the toolbar.
pub const LABEL: &str = "Surface";

/// The chip's text: its name and how many rows it keeps ("Surface 12"), which is also what it is called for
/// assistive technology (it reads as a toggle, on or off).
pub fn chip_text(count: usize) -> String {
    format!("{LABEL} {count}")
}

/// Words in a key that make it part of a material's surface (lower case, matched anywhere in the key).
const WORDS: [&str; 9] = ["tint", "gloss", "normal", "specular", "occlusion", "rough", "metal", "detail", "uvscale"];

/// The asset types the filter is offered for.
pub fn offered_for(type_name: &str) -> bool {
    type_name.eq_ignore_ascii_case("material")
}

/// Property `def` is part of a material's surface: a texture map (a key ending in `Map`), or a key naming a tint,
/// a normal, gloss, specular, occlusion, roughness, metalness, detail or UV scale. Matched by key, ignoring case.
pub fn is_surface(def: &PropertyDef) -> bool {
    let key = def.key.to_ascii_lowercase();
    key.ends_with("map") || WORDS.iter().any(|w| key.contains(w))
}

/// How many rows the deffile shows that the filter would keep (the chip's count).
pub fn count(form: &Form, hidden: &dyn Fn(usize) -> bool) -> usize {
    form.props.iter().enumerate().filter(|(i, p)| !hidden(*i) && is_surface(&p.def)).count()
}

#[cfg(test)]
mod tests {
    use ap_gdf::{AssetSchema, PropertyKind};
    use ap_model::record::Values;

    use super::*;

    fn def(key: &str) -> PropertyDef {
        PropertyDef::new(key, key, "S", PropertyKind::Text, "")
    }

    #[test]
    fn maps_tints_normals_and_gloss_are_surface_and_the_rest_is_not() {
        for key in [
            "colorMap",
            "normalMap",
            "glossMap",
            "specColorMap",
            "detailNormalMap",
            "colorTint",
            "specColorTint",
            "glossRangeMin",
            "glossRangeMax",
            "normalHeightScale",
            "occlusionAmount",
            "detailScaleX",
            "UVScale",
        ] {
            assert!(is_surface(&def(key)), "{key}");
        }
        for key in ["materialType", "surfaceType", "blendFunc", "clampU", "sort", "usage", "mapping"] {
            assert!(!is_surface(&def(key)), "{key}");
        }
    }

    #[test]
    fn the_filter_is_offered_for_materials_only_and_counts_rows_shown() {
        assert!(offered_for("material") && offered_for("Material"));
        assert!(!offered_for("xmodel") && !offered_for("weapon"));
        let props = ["colorMap", "colorTint", "materialType", "glossRangeMin"].map(def).to_vec();
        let form = Form::build(Some(&AssetSchema::new("material", "material.gdf", props)), &Values::new());
        assert_eq!(count(&form, &|_| false), 3);
        assert_eq!(count(&form, &|i| i == 0), 2, "a row the deffile hides counts for nothing");
    }

    #[test]
    fn the_chip_names_itself_and_counts_its_rows() {
        assert_eq!(chip_text(12), "Surface 12");
    }
}
