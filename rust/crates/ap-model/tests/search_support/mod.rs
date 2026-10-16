//! Shared by the search tests: a plain asset that implements `AssetView`, and a lookup over a few known names.
#![allow(dead_code, reason = "each test file uses its own part")]

use std::ops::ControlFlow;
use std::sync::Arc;

use ap_gdf::{AssetSchema, PropertyDef, PropertyKind};
use ap_model::query::AssetView;
use ap_model::validate::Lookup;

pub struct TestAsset {
    pub name: String,
    pub ty: String,
    pub gdt: String,
    pub props: Vec<(String, String)>,
    pub ext: Vec<(String, String)>,
    pub changed: bool,
    pub problems: bool,
    pub schema: Option<Arc<AssetSchema>>,
}

impl TestAsset {
    pub fn new(name: &str, ty: &str, gdt: &str) -> Self {
        TestAsset {
            name: name.into(),
            ty: ty.into(),
            gdt: gdt.into(),
            props: Vec::new(),
            ext: Vec::new(),
            changed: false,
            problems: false,
            schema: None,
        }
    }

    pub fn prop(mut self, k: &str, v: &str) -> Self {
        self.props.push((k.into(), v.into()));
        self
    }

    pub fn ext(mut self, k: &str, v: &str) -> Self {
        self.ext.push((k.into(), v.into()));
        self
    }

    pub fn changed(mut self) -> Self {
        self.changed = true;
        self
    }

    pub fn problems(mut self) -> Self {
        self.problems = true;
        self
    }

    pub fn schema(mut self, s: &Arc<AssetSchema>) -> Self {
        self.schema = Some(s.clone());
        self
    }
}

fn walk(pairs: &[(String, String)], visit: &mut dyn FnMut(&str, &str) -> ControlFlow<()>) {
    for (k, v) in pairs {
        if visit(k, v).is_break() {
            return;
        }
    }
}

impl AssetView for TestAsset {
    fn name(&self) -> &str {
        &self.name
    }
    fn type_name(&self) -> &str {
        &self.ty
    }
    fn gdt_name(&self) -> &str {
        &self.gdt
    }
    fn props(&self, visit: &mut dyn FnMut(&str, &str) -> ControlFlow<()>) {
        walk(&self.props, visit);
    }
    fn extension_props(&self, visit: &mut dyn FnMut(&str, &str) -> ControlFlow<()>) {
        walk(&self.ext, visit);
    }
    fn changed_this_session(&self) -> bool {
        self.changed
    }
    fn has_problems(&self) -> bool {
        self.problems
    }
    fn schema(&self) -> Option<&AssetSchema> {
        self.schema.as_deref()
    }
}

/// A weapon-ish schema: damage 100, fireType "auto", a toggle defaulting to 1, an unnamed-default text.
pub fn weapon_schema() -> Arc<AssetSchema> {
    let mut damage = PropertyDef::new("damage", "Damage", "Stats", PropertyKind::Number, "");
    damage.default = "100".into();
    let mut fire = PropertyDef::new("fireType", "Fire", "Stats", PropertyKind::Choice, "");
    fire.default = "auto".into();
    fire.choices = vec!["auto".into(), "single".into()];
    let mut ads = PropertyDef::new("Ads", "ADS", "Stats", PropertyKind::Toggle, "");
    ads.default = "1".into();
    let note = PropertyDef::new("note", "Note", "Stats", PropertyKind::Text, "");
    Arc::new(AssetSchema::new("weapon", "weapon.gdf", vec![damage, fire, ads, note]))
}

pub fn assets_of(list: &[TestAsset]) -> Vec<&TestAsset> {
    list.iter().collect()
}

pub fn names<'a>(hits: &[&'a TestAsset]) -> Vec<&'a str> {
    hits.iter().map(|a| a.name.as_str()).collect()
}

/// A lookup that knows the assets it is given and the shipped names it is given.
pub struct Known {
    pub assets: Vec<(&'static str, &'static str)>,
    pub shipped: Vec<(&'static str, &'static str)>,
    pub file_problem: Option<&'static str>,
}

impl Known {
    pub fn new(assets: &[(&'static str, &'static str)]) -> Self {
        Known { assets: assets.to_vec(), shipped: Vec::new(), file_problem: None }
    }
}

impl Lookup for Known {
    fn asset_exists(&self, ref_type: &str, name: &str) -> bool {
        self.assets.iter().any(|(t, n)| *t == ref_type && *n == name)
    }
    fn shipped(&self, ref_type: &str, name: &str) -> bool {
        self.shipped.iter().any(|(t, n)| *t == ref_type && *n == name)
    }
    fn file_problem(&self, _def: &PropertyDef, _value: &str) -> Option<String> {
        self.file_problem.map(str::to_owned)
    }
}
