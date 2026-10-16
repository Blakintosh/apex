//! The editing schema an asset type gets from its deffile (C# `Models/Schema.cs`): one [`PropertyDef`] per key, in
//! form order, saying how the property editor shows and edits it.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::ci::{eq_ignore_case, fold};

/// How the editor edits a property.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PropertyKind {
    Text,
    Number,
    Toggle,
    Choice,
    AssetRef,
}

/// A Text property that references a file on disk (for the preview pane).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
pub enum PropertyFileKind {
    #[default]
    None,
    Texture,
    Model,
    Anim,
    Path,
}

/// The tailored editor a Text property gets.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
pub enum PropertyTextEditor {
    #[default]
    Plain,
    /// "r g b a" floats with a swatch and a picker.
    Color,
    /// A file name picked from the files in `relative_root`.
    FileList,
    /// A bone (tag) name of the model named by `model_keys`.
    Bone,
    /// One item per line (the deffile's Text entries), edited as a list.
    Lines,
}

/// One editable property of an asset type.
#[derive(Clone, Debug, PartialEq)]
pub struct PropertyDef {
    pub key: String,
    pub label: String,
    pub category: String,
    pub kind: PropertyKind,
    pub description: String,
    pub default: String,
    /// The deffile's sub-section under `category` ("LOD 1" for `BeginCategory("LODs.LOD 1")`); empty when none.
    pub subgroup: String,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    /// A whole-number field (the deffile's int entries).
    pub is_integer: bool,
    pub choices: Vec<String>,
    /// What each choice is shown as; `None` when the values are shown as they are.
    pub choice_labels: Option<Vec<String>>,
    pub ref_type: String,
    /// The vector entry this number is a component of, by its first component's key; `None` for a property of
    /// its own.
    pub vector_key: Option<String>,
    /// The vector's own title ("Position Offset (x,y)").
    pub vector_title: Option<String>,
    /// This component's name within its vector ("X", or the deffile's `.SetLabels`: "Forward").
    pub vector_part: Option<String>,
    pub file_kind: PropertyFileKind,
    /// The root-relative folder the file resolves under ("model_export/"); empty if unspecified.
    pub relative_root: String,
    /// Whether the deffile shows this entry for a default-state asset (`.Show(false)` entries are plumbing).
    pub default_visible: bool,
    pub text_editor: PropertyTextEditor,
    /// The deffile's file-type filter ("Collision Map Files (*.map)").
    pub file_filter: String,
    /// A Color entry offers alpha (`.SetShowAlpha`; on unless the deffile turns it off).
    pub show_alpha: bool,
    /// A BoneCombo's model keys: the properties naming the xmodel whose bones it offers.
    pub model_keys: Vec<String>,
    /// The extension whose field this is; empty for a deffile property.
    pub extension: String,
}

impl PropertyDef {
    pub fn new(key: &str, label: &str, category: &str, kind: PropertyKind, description: &str) -> Self {
        PropertyDef {
            key: key.to_owned(),
            label: label.to_owned(),
            category: category.to_owned(),
            kind,
            description: description.to_owned(),
            default: String::new(),
            subgroup: String::new(),
            min: 0.0,
            max: 0.0,
            step: 1.0,
            is_integer: false,
            choices: Vec::new(),
            choice_labels: None,
            ref_type: String::new(),
            vector_key: None,
            vector_title: None,
            vector_part: None,
            file_kind: PropertyFileKind::None,
            relative_root: String::new(),
            default_visible: true,
            text_editor: PropertyTextEditor::Plain,
            file_filter: String::new(),
            show_alpha: true,
            model_keys: Vec::new(),
            extension: String::new(),
        }
    }

    pub fn has_range(&self) -> bool {
        self.kind == PropertyKind::Number && self.max > self.min
    }

    /// A stored choice as the dropdown shows it: its label, or "custom: x" for a value a labelled list lacks.
    pub fn choice_label(&self, value: &str) -> String {
        let Some(labels) = &self.choice_labels else { return value.to_owned() };
        if let Some(i) = self.choices.iter().position(|c| eq_ignore_case(c, value)) {
            return labels.get(i).cloned().unwrap_or_default();
        }
        if value.is_empty() { String::new() } else { format!("custom: {value}") }
    }
}

/// An asset type's editing schema: its properties in form order.
#[derive(Debug)]
pub struct AssetSchema {
    pub type_name: String,
    pub gdf_name: String,
    pub properties: Vec<PropertyDef>,
    by_key: OnceLock<HashMap<String, usize>>,
}

impl Clone for AssetSchema {
    fn clone(&self) -> Self {
        AssetSchema::new(&self.type_name, &self.gdf_name, self.properties.clone())
    }
}

impl PartialEq for AssetSchema {
    fn eq(&self, other: &Self) -> bool {
        self.type_name == other.type_name && self.gdf_name == other.gdf_name && self.properties == other.properties
    }
}

impl AssetSchema {
    pub fn new(type_name: &str, gdf_name: &str, properties: Vec<PropertyDef>) -> Self {
        AssetSchema {
            type_name: type_name.to_owned(),
            gdf_name: gdf_name.to_owned(),
            properties,
            by_key: OnceLock::new(),
        }
    }

    /// The property with `key`, ignoring case. (The C# index threw on a duplicate key; the schemas built here never
    /// have one, and the first wins.)
    pub fn find(&self, key: &str) -> Option<&PropertyDef> {
        let index = self.by_key.get_or_init(|| {
            let mut m = HashMap::with_capacity(self.properties.len());
            for (i, p) in self.properties.iter().enumerate() {
                m.entry(fold(&p.key)).or_insert(i);
            }
            m
        });
        index.get(&fold(key)).map(|&i| &self.properties[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_ignores_case_and_choice_labels_fall_back() {
        let mut p = PropertyDef::new("compression", "Compression", "Image", PropertyKind::Choice, "");
        p.choices = vec!["compressed".into(), "uncompressed".into()];
        p.choice_labels = Some(vec!["Best".into(), "None".into()]);
        assert_eq!(p.choice_label("COMPRESSED"), "Best");
        assert_eq!(p.choice_label("weird"), "custom: weird");
        assert_eq!(p.choice_label(""), "");
        let s = AssetSchema::new("image", "image.gdf", vec![p]);
        assert!(s.find("Compression").is_some());
        assert!(s.find("other").is_none());
        assert!(!s.properties[0].has_range());
    }
}
