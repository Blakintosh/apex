//! APE's `Asset.AddTechsetdefMaterialEntries( "Material", materialType )`: material.awi hands the layout of a
//! material's fields to the techsetdef of its type. APE's entries are single fields, so a tweak shows, files and titles
//! each field it reads by itself, whatever deffile entry added it; the recorder keeps a [`FieldPlace`] per field to say
//! the same. The schema run (no real material type) lays out every type's fields under "Material", in the order most
//! techsetdefs give them, without showing them.

use std::collections::HashSet;

use super::entry::{FieldPlace, RowPart, first_segment, second_segment};
use super::{RecordedEntry, Recording, RecordingAsset};
use crate::ci::eq_ignore_case;
use crate::techset::{TechsetdefTweak, union_layout};
use crate::value::HostError;

/// The names of a vector's or a row's parts.
const PART_NAMES: [&str; 4] = ["X", "Y", "Z", "W"];

/// What part `i` of a vector or row is called when nothing names it: X to W, then its 1-based number.
pub(crate) fn part_name(i: usize) -> String {
    PART_NAMES.get(i).map_or_else(|| (i + 1).to_string(), |s| (*s).to_owned())
}

impl RecordingAsset {
    pub(super) fn add_techsetdef_material_entries(&self, material_type: &str) -> Result<(), HostError> {
        let Some(lib) = self.library() else { return Ok(()) };
        if self.schema_run() {
            let union = union_layout(lib).map_err(HostError)?;
            order_schema(&mut self.state.borrow_mut(), &union);
        } else {
            let tweaks = lib.tweaks_of(material_type).map_err(HostError)?;
            let mut st = self.state.borrow_mut();
            for tweak in &tweaks {
                lay_out(&mut st, tweak);
            }
        }
        Ok(())
    }
}

/// The schema run: each entry goes under the category APE opens ("Material"), where the first of its fields comes in
/// the union. It takes that tweak's title only when the tweak reads all of it and nothing else: a `cg` vector's
/// components mean something different in every type, so one type's title on it would mislead the others.
fn order_schema(st: &mut Recording, union: &[(String, TechsetdefTweak)]) {
    let path = st.category_path.clone();
    let mut placed = HashSet::new();
    for (field, tweak) in union {
        let Some(&i) = st.by_name.get(field) else { continue };
        if !placed.insert(i) {
            continue;
        }
        st.file(i, &path);
        let order = st.next_order();
        let e = &mut st.arena[i];
        e.order = order;
        e.placed = true;
        if tweak.title.is_some() && reads_exactly(tweak, e) {
            e.title.clone_from(&tweak.title);
        }
    }
}

/// True when the tweak's fields are the entry's names.
fn reads_exactly(tweak: &TechsetdefTweak, e: &RecordedEntry) -> bool {
    let has = |list: &[String], name: &str| list.iter().any(|n| eq_ignore_case(n, name));
    tweak.fields.iter().all(|f| has(&e.names, f)) && e.names.iter().all(|n| has(&tweak.fields, n))
}

/// A material type's run: shows each field the tweak reads in the tweak's section, as one row when there are several.
fn lay_out(st: &mut Recording, tweak: &TechsetdefTweak) {
    let fields: Vec<(usize, &String, usize)> =
        tweak.fields.iter().enumerate().filter_map(|(k, f)| Some((k, f, *st.by_name.get(f)?))).collect();
    let Some(&(_, first, _)) = fields.first() else { return };
    let row_key = (fields.len() > 1).then(|| format!("{first}|{}", tweak.element));
    let category = first_segment(&tweak.category);
    st.rank_section(&category);
    for (part, &(k, field, i)) in fields.iter().enumerate() {
        let e = &mut st.arena[i];
        e.visible = true;
        // A `cg` component's deffile default is a bare 0, so the tweak's stands in; a field of its own has a real one.
        let default = if e.kind.is_vector() { tweak.defaults.get(k).cloned() } else { None };
        let place = FieldPlace {
            category: category.clone(),
            subgroup: second_segment(&tweak.category),
            order: st.next_order(),
            title: tweak.title.clone(),
            row: row_key.clone().map(|key| RowPart { key, name: part_name(part) }),
            default,
            range: tweak.range,
        };
        st.tweaked.try_add(field, place);
    }
}
