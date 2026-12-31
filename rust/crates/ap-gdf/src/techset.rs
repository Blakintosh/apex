//! What material.awi's host calls need from the install's ToolsGfx techsetdefs: the material categories and types,
//! and the tweaks that decide which material fields show (C# `Techsetdefs`, over `TechsetdefLibrary`). Reading
//! techsetdefs is IO and their grammar is the renderer's, so this crate takes them through a trait; without a
//! library the host calls answer as if there were no techsetdefs.

use std::cmp::Ordering;

use crate::ci::{cmp_ignore_case, eq_ignore_case};

/// A tweak's numeric range: the smallest and largest value, and the step a nudge moves it by (0 when none given).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TweakRange {
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

/// One material-editor entry group a techsetdef declares: an element's tweak and the GDT fields it reads, in order.
#[derive(Clone, Debug, PartialEq)]
pub struct TechsetdefTweak {
    /// The element (`colorMap`, `colorSampler`, `glossRange`).
    pub element: String,
    /// The tweak's category, possibly dotted (`Style Mask.Swatch 1 (Red mask)`).
    pub category: String,
    /// The tweak's title; `None` when it gives none (samplers keep the deffile's titles).
    pub title: Option<String>,
    pub sort_index: f64,
    /// The GDT fields this tweak lays out, in the element's component order. A field belongs to one tweak of a
    /// material type, so one that another element's tweak took is not listed.
    pub fields: Vec<String>,
    /// What each of `fields` starts with in a new material; empty when the tweak gives none.
    pub defaults: Vec<String>,
    pub range: Option<TweakRange>,
}

/// The techsetdef library as the material host calls see it. Methods may fail (a file mid-save): the failure stops
/// the script run that asked, as the C# exception did.
pub trait TechsetdefLibrary: Send + Sync {
    /// Every material category, sorted (APE's "Material Category" list).
    fn material_categories(&self) -> Result<Vec<String>, String>;
    /// The material types of `category`, sorted; empty when none.
    fn material_types_in(&self, category: &str) -> Result<Vec<String>, String>;
    /// True when `name` is a material type (a techsetdef that declares a category).
    fn is_material_type(&self, name: &str) -> Result<bool, String>;
    /// The tweaks of material type `name` with its includes, sorted by sort index then declaration order.
    fn tweaks_of(&self, name: &str) -> Result<Vec<TechsetdefTweak>, String>;
    /// For every GDT field any techsetdef tweaks, the tweak most files agree on (unordered).
    fn tweak_union(&self) -> Result<Vec<(String, TechsetdefTweak)>, String>;
}

/// `Techsetdefs.UnionLayout`: [`TechsetdefLibrary::tweak_union`] in field order: by sort index, then element
/// (ordinal), then field (ignoring case). The layout of a material before its type is known.
pub fn union_layout(library: &dyn TechsetdefLibrary) -> Result<Vec<(String, TechsetdefTweak)>, String> {
    let mut union = library.tweak_union()?;
    union.sort_by(|(ka, a), (kb, b)| {
        a.sort_index
            .partial_cmp(&b.sort_index)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.element.cmp(&b.element))
            .then_with(|| cmp_ignore_case(ka, kb))
    });
    Ok(union)
}

/// `Techsetdefs.NewMaterialType`: the type a new material starts as: `lit` when the Geometry category has it,
/// otherwise Geometry's first type; `None` without a library or when it can't be read.
pub fn new_material_type(library: Option<&dyn TechsetdefLibrary>) -> Option<String> {
    let types = library?.material_types_in("Geometry").ok()?;
    types.iter().find(|t| eq_ignore_case(t, "lit")).or(types.first()).cloned()
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    /// A small in-memory library for tests: two categories, three types.
    pub struct FakeLibrary {
        pub types: Vec<(&'static str, &'static str)>,
        pub tweaks: Vec<(&'static str, TechsetdefTweak)>,
        pub union: Vec<(String, TechsetdefTweak)>,
    }

    pub fn tweak(element: &str, category: &str, title: Option<&str>, sort: f64, fields: &[&str]) -> TechsetdefTweak {
        TechsetdefTweak {
            element: element.into(),
            category: category.into(),
            title: title.map(Into::into),
            sort_index: sort,
            fields: fields.iter().map(|f| (*f).to_owned()).collect(),
            defaults: Vec::new(),
            range: None,
        }
    }

    impl TechsetdefLibrary for FakeLibrary {
        fn material_categories(&self) -> Result<Vec<String>, String> {
            let mut c: Vec<String> = self.types.iter().map(|(_, c)| (*c).to_owned()).collect();
            c.sort();
            c.dedup();
            Ok(c)
        }
        fn material_types_in(&self, category: &str) -> Result<Vec<String>, String> {
            Ok(self.types.iter().filter(|(_, c)| *c == category.trim()).map(|(t, _)| (*t).to_owned()).collect())
        }
        fn is_material_type(&self, name: &str) -> Result<bool, String> {
            Ok(self.types.iter().any(|(t, _)| *t == name.trim()))
        }
        fn tweaks_of(&self, name: &str) -> Result<Vec<TechsetdefTweak>, String> {
            Ok(self.tweaks.iter().filter(|(t, _)| *t == name).map(|(_, w)| w.clone()).collect())
        }
        fn tweak_union(&self) -> Result<Vec<(String, TechsetdefTweak)>, String> {
            Ok(self.union.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::*;
    use super::*;

    #[test]
    fn union_layout_orders_by_sort_element_then_field() {
        let lib = FakeLibrary {
            types: vec![("unlit", "Geometry"), ("lit", "Geometry")],
            tweaks: vec![],
            union: vec![
                ("b".into(), tweak("e2", "Material", None, 1.0, &["b"])),
                ("A".into(), tweak("e1", "Material", None, 1.0, &["A"])),
                ("z".into(), tweak("e0", "Material", None, 0.5, &["z"])),
                ("a2".into(), tweak("e1", "Material", None, 1.0, &["a2"])),
            ],
        };
        let order: Vec<String> = union_layout(&lib).unwrap().into_iter().map(|(k, _)| k).collect();
        assert_eq!(order, ["z", "A", "a2", "b"]);
        assert_eq!(new_material_type(Some(&lib)).as_deref(), Some("lit"));
        assert_eq!(new_material_type(None), None);
    }
}
