//! The techsetdef library as material.awi's host calls see it: `ap-gdf`'s [`TechsetdefLibrary`] trait over this
//! crate's library, so the material deffile's overlays follow the install's techsetdefs (C# `Techsetdefs.Library`).

use ap_gdf::techset::{TechsetdefLibrary as GdfTechsets, TechsetdefTweak};

use super::library::TechsetdefLibrary;

impl GdfTechsets for TechsetdefLibrary {
    fn material_categories(&self) -> Result<Vec<String>, String> {
        TechsetdefLibrary::material_categories(self).map_err(|e| e.to_string())
    }

    fn material_types_in(&self, category: &str) -> Result<Vec<String>, String> {
        TechsetdefLibrary::material_types_in(self, category).map_err(|e| e.to_string())
    }

    fn is_material_type(&self, name: &str) -> Result<bool, String> {
        TechsetdefLibrary::is_material_type(self, name).map_err(|e| e.to_string())
    }

    fn tweaks_of(&self, name: &str) -> Result<Vec<TechsetdefTweak>, String> {
        TechsetdefLibrary::tweaks_of(self, name).map(|t| t.as_ref().clone()).map_err(|e| e.to_string())
    }

    fn tweak_union(&self) -> Result<Vec<(String, TechsetdefTweak)>, String> {
        TechsetdefLibrary::tweak_union(self).map(|u| u.as_ref().clone()).map_err(|e| e.to_string())
    }
}
