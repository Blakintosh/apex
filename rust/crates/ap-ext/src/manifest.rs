//! One installed extension as its `extension.json` describes it (C# `ExtensionManifest` and its parts): data that
//! adds sections and fields to asset types Apex already edits. Its values live in the GDT's `.gdtx`
//! (`ap_model::sidecar`), never in the GDT.

use std::fmt;
use std::path::PathBuf;

use ap_gdf::PropertyDef;
use ap_gdf::ci::eq_ignore_case;

use crate::rule::Rule;

/// `weapon`, in a target or an assetRef's refType: every weapon type.
pub const WEAPON_FAMILY: &str = "weapon";

/// A weapon type (bulletweapon, dualwieldweapon, the mock's weapon…), not weaponcamo or sharedweaponsounds.
pub fn is_weapon(type_name: &str) -> bool {
    let (t, w) = (type_name.as_bytes(), WEAPON_FAMILY.as_bytes());
    t.len() >= w.len() && t[t.len() - w.len()..].eq_ignore_ascii_case(w)
}

/// An installed extension.
#[derive(Debug, Clone)]
pub struct Manifest {
    pub id: String,
    /// Shown in tooltips and the module question; at most 32 characters, made displayable.
    pub version: String,
    /// The extension's name in Apex's own sentences; empty for none (see [`Manifest::display_title`]).
    pub title: String,
    /// The line at the top of a form whose asset has the extension off (with Turn on beside it).
    pub off_notice: Option<String>,
    /// A line under the extension's first section header while it is on.
    pub notice: Option<String>,
    /// Where the extension's values are consumed: decides whether [`Manifest::notice`] shows.
    pub consumer: Option<Consumer>,
    pub export: Option<Export>,
    /// The manifest file, for the provenance tooltip.
    pub path: PathBuf,
    pub targets: Vec<String>,
    /// The per-asset on/off key; `None` when the extension is always on.
    pub enabled_by: Option<String>,
    pub sections: Vec<Section>,
    /// What the loader set aside in this manifest (unknown members, rules that didn't parse).
    pub notes: Vec<String>,
    /// The preview module, its path checked to stay inside the extension's folder. Naming it loads nothing.
    pub simulator: Option<SimulatorModuleRef>,
}

impl Manifest {
    pub fn provides_recoil(&self) -> bool {
        self.simulator.as_ref().and_then(|s| s.kind.as_deref()) == Some("weapon-recoil")
    }

    /// The title, else the id.
    pub fn display_title(&self) -> &str {
        if self.title.is_empty() { &self.id } else { &self.title }
    }

    /// Whether the extension adds to `type_name`: a target names a type as the GDTs do, or is `weapon` (every weapon
    /// type, so a weapon type a later deffile adds is covered).
    pub fn adds_to(&self, type_name: &str) -> bool {
        self.targets
            .iter()
            .any(|t| eq_ignore_case(t, type_name) || (eq_ignore_case(t, WEAPON_FAMILY) && is_weapon(type_name)))
    }

    /// Every flat field of every section, in form order.
    pub fn fields(&self) -> impl Iterator<Item = &Field> {
        self.sections.iter().flat_map(|s| s.fields.iter())
    }

    pub fn records(&self) -> impl Iterator<Item = &RecordList> {
        self.sections.iter().flat_map(|s| s.records.iter())
    }
}

/// `simulator.module`: as written, and resolved inside the extension's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimulatorModuleRef {
    pub kind: Option<String>,
    pub bindings: std::collections::BTreeMap<String, String>,
    pub module: String,
    pub full_path: PathBuf,
    pub folder: PathBuf,
}

/// `export`: an asset's values as text for the clipboard (`ini-section`, the only format).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    pub format: String,
    /// The first line; `{asset}` is the asset's name.
    pub header: String,
    /// What the palette and the header's button call it.
    pub command: String,
}

pub const INI_SECTION: &str = "ini-section";

/// `consumer`: a file in the install that carries `contains` while the tool reading the values is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consumer {
    pub alternate_file: Option<String>,
    pub file: String,
    pub contains: String,
}

/// A section of an extension's fields: its own header in the editor, after the deffile's sections.
#[derive(Debug, Clone)]
pub struct Section {
    pub title: String,
    /// `None` when the section always shows (no rule, or one that didn't parse).
    pub rule: Option<Rule>,
    pub fields: Vec<Field>,
    pub records: Vec<RecordList>,
    /// Folded to its header while none of its rows holds a value; the view's, for the session.
    pub collapsed_unless_set: bool,
    pub notice: Option<String>,
}

/// One row of a section: a flat field or a record table.
#[derive(Debug, Clone, Copy)]
pub enum Item<'a> {
    Field(&'a Field),
    List(&'a RecordList),
}

impl<'a> Item<'a> {
    /// The row's key: a field's, or a table's pattern (`wtKick#`).
    pub fn key(&self) -> &'a str {
        match self {
            Item::Field(f) => &f.def.key,
            Item::List(l) => &l.def.key,
        }
    }

    pub fn def(&self) -> &'a PropertyDef {
        match self {
            Item::Field(f) => &f.def,
            Item::List(l) => &l.def,
        }
    }

    pub fn rule(&self) -> Option<&'a Rule> {
        match self {
            Item::Field(f) => f.rule.as_ref(),
            Item::List(l) => l.rule.as_ref(),
        }
    }
}

impl Section {
    /// The rows in the form's order: the fields in order, each followed by the lists placed after it (`after`), then
    /// every other list (a list whose field isn't in this section goes last).
    pub fn items(&self) -> Vec<Item<'_>> {
        let mut out = Vec::with_capacity(self.fields.len() + self.records.len());
        for field in &self.fields {
            out.push(Item::Field(field));
            for list in &self.records {
                if list.after.as_deref().is_some_and(|a| eq_ignore_case(a, &field.def.key)) {
                    out.push(Item::List(list));
                }
            }
        }
        for list in &self.records {
            let placed =
                list.after.as_deref().is_some_and(|a| self.fields.iter().any(|f| eq_ignore_case(&f.def.key, a)));
            if !placed {
                out.push(Item::List(list));
            }
        }
        out
    }
}

/// One flat extension field.
#[derive(Debug, Clone)]
pub struct Field {
    /// Category is the section title; `extension` is the extension's id.
    pub def: PropertyDef,
    pub rule: Option<Rule>,
    /// The named parts of a comma-joined value (`parts`), each edited on a row of its own; `None` for a plain field.
    pub parts: Option<Vec<PropertyDef>>,
}

/// A record list: numbered keys (`wtKick1`, `wtKick2`…) whose values are records of comma-joined columns, edited as
/// one table.
#[derive(Debug, Clone)]
pub struct RecordList {
    /// The table's row: key is the pattern as the manifest spells it (`wtKick#`), category the section title.
    pub def: PropertyDef,
    /// The keys' stem: `wtKick` for `wtKick#`.
    pub base: String,
    pub max_rows: Option<usize>,
    pub columns: Vec<Column>,
    pub checks: Vec<Check>,
    /// Columns (by index) no two rows may share all of.
    pub unique: Vec<usize>,
    pub rule: Option<Rule>,
    /// The key of the section's field this table sits right after; `None`: after every field.
    pub after: Option<String>,
    pub combines: Vec<Combine>,
    pub(crate) display: Vec<DisplayColumn>,
}

/// One column of the table as shown: a stored column, or a combined group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayColumn {
    Column(usize),
    Combine(usize),
}

impl RecordList {
    /// Builds the display columns: each stored column, except that a combined group shows as one choice where its
    /// first column was and a hidden column doesn't show.
    pub(crate) fn finish(mut self) -> Self {
        let mut display = Vec::with_capacity(self.columns.len());
        for (i, c) in self.columns.iter().enumerate() {
            if c.hidden {
                continue;
            }
            if let Some(g) = self.combines.iter().position(|g| g.columns.contains(&i)) {
                if self.combines[g].columns[0] == i {
                    display.push(DisplayColumn::Combine(g));
                }
                continue;
            }
            display.push(DisplayColumn::Column(i));
        }
        self.display = display;
        self
    }

    pub fn display_columns(&self) -> &[DisplayColumn] {
        &self.display
    }

    /// A display column's editor definition.
    pub fn display_def(&self, column: DisplayColumn) -> &PropertyDef {
        match column {
            DisplayColumn::Column(i) => &self.columns[i].def,
            DisplayColumn::Combine(g) => &self.combines[g].def,
        }
    }

    /// Row `number`'s key.
    pub fn key_of(&self, number: usize) -> String {
        format!("{}{number}", self.base)
    }

    /// The row number `key` stands for (any digits after the stem, any case), or `None` when it isn't one of the
    /// list's keys.
    pub fn number_of(&self, key: &str) -> Option<u32> {
        number_of(&self.base, key)
    }

    /// The index of the column named `name` (any case).
    pub fn column(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| eq_ignore_case(&c.name, name))
    }
}

/// The row number `key` stands for in a list whose stem is `base`: the stem (any case) followed only by digits.
pub fn number_of(base: &str, key: &str) -> Option<u32> {
    let mut chars = key.chars();
    for b in base.chars() {
        match chars.next() {
            Some(c) if crate::text::same_char_ci(c, b) => {}
            _ => return None,
        }
    }
    let rest = chars.as_str();
    if rest.is_empty() {
        return None;
    }
    let mut n: u32 = 0;
    for c in rest.bytes() {
        if !c.is_ascii_digit() || n > 100_000_000 {
            return None;
        }
        n = n * 10 + u32::from(c - b'0');
    }
    Some(n)
}

/// One column of a record: a field between commas.
#[derive(Debug, Clone)]
pub struct Column {
    /// The name rules and checks read it by.
    pub name: String,
    /// The cell's editor: kind, label, description, default (what an empty field means), range and choices.
    pub def: PropertyDef,
    /// Text the field starts with in the record (`slot:`); the cell edits what follows it.
    pub prefix: String,
    /// Found by its prefix anywhere after the positional fields and written last; left out when empty.
    pub named: bool,
    /// May be left out at the end of the record.
    pub optional: bool,
    /// Never shown: a field the record format needs and nobody edits. Always has a default.
    pub hidden: bool,
}

/// Stored columns shown as one labelled choice (`combine`): each choice's value is the columns' values joined by
/// commas (a field can't hold one, so splitting it back is exact).
#[derive(Debug, Clone)]
pub struct Combine {
    pub name: String,
    pub def: PropertyDef,
    /// The stored columns it stands for, by index, in the manifest's order.
    pub columns: Vec<usize>,
}

/// A row problem: when `rule` (over the row's columns by name) holds, `message` is on the row.
#[derive(Debug, Clone)]
pub struct Check {
    pub rule: Rule,
    pub message: String,
}

/// How much of an extension a diagnostic cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Problem {
    /// Something was ignored; everything else loaded.
    Note,
    /// A field, section or member was left out.
    Skipped,
    /// The whole extension was left out.
    Disabled,
}

/// What loading or merging an extension had to say, for the startup notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub extension: String,
    pub problem: Problem,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.extension, self.message)
    }
}
