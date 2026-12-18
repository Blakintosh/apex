//! APE's `Asset.AddTechsetdefMaterialEntries( "Material", materialType )`: material.awi hands the layout of a
//! material's fields to the techsetdef of its type. Each entry a tweak reads is shown, filed under the tweak's
//! section in sort order and titled by it. The schema run (no real material type) lays out every type's fields under
//! "Material", in the order most techsetdefs give them, without showing them.

use std::collections::HashSet;

use super::RecordingAsset;
use super::entry::{ComponentPlace, first_segment, second_segment};
use crate::ci::eq_ignore_case;
use crate::techset::{TechsetdefTweak, union_layout};
use crate::value::HostError;

impl RecordingAsset {
    pub(super) fn add_techsetdef_material_entries(&self, material_type: &str) -> Result<(), HostError> {
        let Some(lib) = self.library() else { return Ok(()) };
        let schema_run = self.schema_run();
        // The schema run places each field by its own vote (`own` set); a type's run places an element's fields
        // together.
        let tweaks: Vec<(Option<String>, TechsetdefTweak)> = if schema_run {
            union_layout(lib).map_err(HostError)?.into_iter().map(|(k, t)| (Some(k), t)).collect()
        } else {
            lib.tweaks_of(material_type).map_err(HostError)?.into_iter().map(|t| (None, t)).collect()
        };
        let mut st = self.state.borrow_mut();
        let mut placed = HashSet::new();
        for (own, tweak) in &tweaks {
            let mut only: Option<usize> = None;
            let mut single = true;
            for field in &tweak.fields {
                let Some(&e) = st.by_name.get(field) else { continue };
                single &= only.is_none_or(|o| o == e);
                only.get_or_insert(e);
                if own.as_ref().is_some_and(|own| !eq_ignore_case(own, field)) {
                    continue;
                }
                if !placed.insert(e) {
                    continue;
                }
                // The schema files every techsetdef field under the category APE opens ("Material"); an asset's own
                // run files each under its tweak's section, which the editor arranges the form by.
                let path = if schema_run { st.category_path.clone() } else { tweak.category.clone() };
                st.file(e, &path);
                st.arena[e].order = st.next_order();
                st.arena[e].placed = true;
                if !schema_run {
                    st.arena[e].visible = true;
                }
            }
            let Some(only) = only else { continue };
            if !schema_run && partial_components(&mut st, only, tweak) {
                continue;
            }
            if single && let Some(title) = &tweak.title {
                st.arena[only].title = Some(title.clone());
            }
        }
        Ok(())
    }
}

/// A tweak over some (not all) components of a vector entry (`float1( "blurRadius" ) { x = <cg01_x> }`): each
/// component it reads takes the tweak's title, section, default and range instead of the whole entry taking one
/// title. False when the tweak reads every component (a glossRange over its min and max): the entry stays whole.
fn partial_components(st: &mut super::Recording, i: usize, tweak: &TechsetdefTweak) -> bool {
    let names = &st.arena[i].names;
    let indices: Vec<usize> =
        tweak.fields.iter().filter_map(|f| names.iter().position(|n| eq_ignore_case(n, f))).collect();
    if names.len() < 2 || indices.is_empty() || indices.len() >= names.len() {
        return false;
    }
    let category = first_segment(&tweak.category);
    st.rank_section(&category);
    let key = (indices.len() > 1).then(|| format!("{}|{}", st.arena[i].primary_name(), tweak.element));
    let mut parts = st.arena[i].parts.take().unwrap_or_default();
    for &c in &indices {
        let part = match c {
            0..=3 => ["X", "Y", "Z", "W"][c].to_owned(),
            _ => (c + 1).to_string(),
        };
        let place = ComponentPlace {
            category: category.clone(),
            subgroup: second_segment(&tweak.category),
            order: st.next_order(),
            title: tweak.title.clone(),
            part,
            vector_key: key.clone(),
            default: tweak.default.clone(),
            range: tweak.range,
        };
        parts.insert(c, place);
    }
    st.arena[i].parts = Some(parts);
    true
}
