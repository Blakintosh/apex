//! What a `GenerateUI` run records: one [`RecordedEntry`] per `AddEntry_*` call, with everything the chained
//! modifiers set on it, and the bookkeeping that files entries into sections ([`Recording`]).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::ci::{CiMap, CiSet};
use crate::runtime::{ComponentLayout, EntryLayout};
use crate::techset::TweakRange;
use crate::text::clean_title;
use crate::value::Scalar;

/// The deffile factory an entry came from (`AddEntry_Float` → `Float`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum EntryKind {
    String,
    Float,
    Int,
    CheckBox,
    Combo,
    AssetCombo,
    Path,
    XModel,
    Texture,
    Label,
    Text,
    BoneCombo,
    FileCombo,
    Color,
    Vector2,
    Vector3,
    Vector4,
    ButtonGroup,
    LensFlare,
}

impl EntryKind {
    pub fn is_vector(self) -> bool {
        matches!(self, EntryKind::Vector2 | EntryKind::Vector3 | EntryKind::Vector4)
    }

    /// Labels and button groups are layout, never properties.
    pub fn is_layout(self) -> bool {
        matches!(self, EntryKind::Label | EntryKind::ButtonGroup)
    }
}

/// A vector component a techsetdef tweak files on its own: its section and place there, and how it reads.
#[derive(Clone, Debug, PartialEq)]
pub struct ComponentPlace {
    pub category: String,
    pub subgroup: String,
    pub order: i32,
    pub title: Option<String>,
    /// "X".."W", or the component's 1-based number past the fourth.
    pub part: String,
    /// The vector's key plus the tweak's element when the tweak reads several components (they stay one row).
    pub vector_key: Option<String>,
    pub default: Option<String>,
    pub range: Option<TweakRange>,
}

/// One button of a ButtonGroup: `.AddButton( "Add Item", "", "void AddItem( asset Asset, const string& params )", "4" )`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedButton {
    pub label: String,
    pub callback: String,
    pub param: String,
}

/// One UI entry recorded while `GenerateUI` ran.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordedEntry {
    pub kind: EntryKind,
    /// One key, or one per component for a vector.
    pub names: Vec<String>,
    /// The factory's defaults, one per name for a vector.
    pub defaults: Vec<Scalar>,
    pub has_range: bool,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub step_set: bool,
    pub combo_options: String,
    pub asset_type: String,
    /// `.SetRelativePath("model_export/")`: the root-relative folder of a file entry.
    pub relative_path: String,
    /// `.SetFileFilter("… (*.ext)")`.
    pub file_filter: String,
    /// `AddEntry_BoneCombo( id, "gunModel" )`: the key(s) naming the model whose bones it lists.
    pub model_keys: String,
    pub show_alpha: bool,
    /// `.SetLabels( "Forward", "Right", "Up", "" )`: vector component labels.
    pub labels: Option<Vec<String>>,
    pub title: Option<String>,
    pub tool_tip: Option<String>,
    pub category: String,
    pub subgroup: String,
    pub save: bool,
    pub visible: bool,
    pub enabled: bool,
    /// The value came from a real asset, so `SetDefaultValue` must not replace it.
    pub seeded: bool,
    /// The current value queries answer with.
    pub value: Scalar,
    /// A duplicate registration: never mapped.
    pub dead: bool,
    /// The script read `value` (so a seeded value can steer the run).
    pub value_read: bool,
    /// Place within its section: registration order, or its techset tweak's.
    pub order: i32,
    /// `ShowEntry` or a techset tweak filed it, rather than where it was registered.
    pub placed: bool,
    /// Combo options the host computes per asset (`GetTechsetdefTypes`): no static list.
    pub options_per_asset: bool,
    pub parts: Option<BTreeMap<usize, ComponentPlace>>,
    pub buttons: Option<Vec<RecordedButton>>,
}

impl RecordedEntry {
    pub fn new(kind: EntryKind) -> Self {
        RecordedEntry {
            kind,
            names: Vec::new(),
            defaults: Vec::new(),
            has_range: false,
            min: 0.0,
            max: 0.0,
            step: 1.0,
            step_set: false,
            combo_options: String::new(),
            asset_type: String::new(),
            relative_path: String::new(),
            file_filter: String::new(),
            model_keys: String::new(),
            show_alpha: true,
            labels: None,
            title: None,
            tool_tip: None,
            category: "General".to_owned(),
            subgroup: String::new(),
            save: true,
            visible: true,
            enabled: true,
            seeded: false,
            value: Scalar::Null,
            dead: false,
            value_read: false,
            order: 0,
            placed: false,
            options_per_asset: false,
            parts: None,
            buttons: None,
        }
    }

    /// The entry's key: its first name, or "".
    pub fn primary_name(&self) -> &str {
        self.names.first().map_or("", String::as_str)
    }
}

/// A recording: the entries in registration order and where they were filed.
#[derive(Default, Debug)]
pub struct Recording {
    /// Every entry made, dead duplicates included (controls point into this).
    pub(crate) arena: Vec<RecordedEntry>,
    /// The registered (live) entries, by arena index, in registration order.
    pub(crate) registered: Vec<usize>,
    pub(crate) by_name: CiMap<usize>,
    pub(crate) category_path: String,
    pub(crate) order: i32,
    /// When each section first received an entry: sections appear in that order.
    pub(crate) section_rank: HashMap<String, i32>,
    /// Option strings `GetTechsetdefTypes` handed out, by identity.
    pub(crate) per_asset_options: Vec<Arc<str>>,
    /// Entry names the script queried (`GetEntryValue`…, `GetEntryControl`/`Variable`): the read-set.
    pub queried_names: CiSet,
    /// The script called `GetName`.
    pub name_read: bool,
    /// Keys read before any entry for them was added: the run depends on their saved values too.
    pub unregistered_reads: CiSet,
}

impl Recording {
    /// The registered entries in registration order.
    pub fn entries(&self) -> impl Iterator<Item = &RecordedEntry> {
        self.registered.iter().map(|&i| &self.arena[i])
    }

    /// The registered entries in form order: sections by first use, then by order within one (a stable sort).
    pub fn entries_in_form_order(&self) -> Vec<&RecordedEntry> {
        let mut v: Vec<&RecordedEntry> = self.entries().collect();
        v.sort_by_key(|e| self.sort_key(e));
        v
    }

    fn rank(&self, category: &str) -> i64 {
        self.section_rank.get(category).map_or(i64::from(i32::MAX), |&r| i64::from(r))
    }

    /// Form position: the entry's section in order of first use, then its order within the section.
    pub fn sort_key(&self, e: &RecordedEntry) -> i64 {
        (self.rank(&e.category) << 32) | i64::from(e.order as u32)
    }

    /// The layout of a component filed on its own: its tweak's section and order, title, default and range.
    pub fn part_layout(&self, part: &ComponentPlace) -> EntryLayout {
        let title = match (&part.vector_key, &part.title) {
            (None, t) => t.clone(),
            (Some(_), Some(t)) => Some(format!("{t} {}", part.part)),
            (Some(_), None) => None,
        };
        let range = part.range;
        EntryLayout {
            category: part.category.clone(),
            title,
            order: (self.rank(&part.category) << 32) | i64::from(part.order as u32),
            placed: true,
            subgroup: part.subgroup.clone(),
            component: Some(ComponentLayout {
                vector_key: part.vector_key.clone(),
                vector_title: if part.vector_key.is_some() { part.title.clone() } else { None },
                vector_part: Some(part.part.clone()),
                default: part.default.clone(),
                min: range.map(|r| r.min),
                max: range.map(|r| r.max),
                step: range.filter(|r| r.step > 0.0).map(|r| r.step),
            }),
        }
    }

    /// Files an entry under `path` ("Section.Sub"): its section and subgroup, ranking the section on first use.
    pub(crate) fn file(&mut self, i: usize, path: &str) {
        let category = first_segment(path);
        self.arena[i].subgroup = second_segment(path);
        self.rank_section(&category);
        self.arena[i].category = category;
    }

    pub(crate) fn rank_section(&mut self, category: &str) {
        if !self.section_rank.contains_key(category) {
            let rank = self.section_rank.len() as i32;
            self.section_rank.insert(category.to_owned(), rank);
        }
    }

    pub(crate) fn next_order(&mut self) -> i32 {
        let o = self.order;
        self.order += 1;
        o
    }
}

/// A category path's section: its first dotted part as a title, "General" when there is none.
pub(crate) fn first_segment(path: &str) -> String {
    if path.is_empty() {
        return "General".to_owned();
    }
    let seg = path.split_once('.').map_or(path, |(a, _)| a);
    clean_title(Some(seg)).unwrap_or_else(|| "General".to_owned())
}

/// A category path's subgroup: everything after its first dot, as a title ("" when none).
pub(crate) fn second_segment(path: &str) -> String {
    path.split_once('.').and_then(|(_, rest)| clean_title(Some(rest))).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments() {
        assert_eq!(first_segment(""), "General");
        assert_eq!(first_segment(" "), "General");
        assert_eq!(first_segment("LODs.LOD 1"), "LODs");
        assert_eq!(second_segment("LODs.LOD 1"), "LOD 1");
        assert_eq!(second_segment("A.B.C"), "B.C");
        assert_eq!(second_segment("A"), "");
    }
}
