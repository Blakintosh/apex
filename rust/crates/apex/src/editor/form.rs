//! The editor's form, pure (AP-EDT-10, -15, -16, -17, -18, -19, -20, -22): which properties an asset shows, in which
//! sections, in which order; each property's state for this asset (its value, where the value comes from, whether it
//! changed, its problem, the deffile's rules); and which lines the form lists for a view and a filter.
//!
//! The view (`editor::AssetEditor`) feeds it what the store and the deffile say and draws the lines it returns.

use std::collections::{HashMap, HashSet};

use ap_gdf::runtime::PropertyRule;
use ap_gdf::{AssetSchema, PropertyDef, PropertyKind};
use ap_gdt::edits::{eq_ignore_case, fold_key};
use ap_model::key_grid::{self, KeyGrid};
use ap_model::record::{KeyChange, Values};
use ap_model::validate::format_range_bound;

/// The view tabs above the form (AP-EDT-18).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum View {
    #[default]
    All,
    Set,
    Changed,
    Problems,
    Overrides,
}

impl View {
    pub const ALL: [View; 5] = [View::All, View::Set, View::Changed, View::Problems, View::Overrides];

    pub fn name(self) -> &'static str {
        match self {
            View::All => "All",
            View::Set => "Set",
            View::Changed => "Changed",
            View::Problems => "Problems",
            View::Overrides => "Overrides",
        }
    }
}

/// The section a key the schema lacks goes in, and the one a type without a schema shows.
pub const OTHER: &str = "Other";
pub const PROPERTIES: &str = "Properties";

/// A section of more properties than this is never shown as a matrix (AP-MTX-02).
const MATRIX_MAX_ROWS: usize = 400;

/// One property of the form, as the deffile's run for this asset laid it out.
#[derive(Clone, Debug)]
pub struct FormProp {
    pub def: PropertyDef,
    pub section: usize,
    /// A key the asset holds that the schema doesn't define (shown as text in "Other").
    pub extra: bool,
    /// An extension's field or record table (AP-EXT-09): which extension, and whether it is a table.
    pub ext: Option<ExtSlot>,
}

/// Where an extension row of the form comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtSlot {
    /// Index into the type's extension schemas.
    pub schema: usize,
    /// A record table (`wtKick#`) rather than a flat field.
    pub list: bool,
}

#[derive(Clone, Debug)]
pub struct Section {
    pub name: String,
    pub props: Vec<usize>,
    /// The grid its keys make, when they make one (AP-MTX-01).
    pub grid: Option<KeyGrid>,
    /// An extension's section: what else the filter finds it by, its extension's id (also as words) and title.
    pub search: Option<String>,
    /// The extension's id, tagged on the heading.
    pub extension: Option<String>,
    /// Folds to its heading while none of its rows holds a value (`collapsedUnlessSet`, AP-EDT-23).
    pub collapsible: bool,
}

impl Section {
    /// The filter names the section itself: every row of it matches (an extension's title or id; `query` lower case).
    pub fn title_matches(&self, query: &str) -> bool {
        !query.is_empty()
            && self.search.is_some()
            && (self.name.to_lowercase().contains(query)
                || self.search.as_deref().is_some_and(|s| s.to_lowercase().contains(query)))
    }
}

/// The properties and sections of one asset's form.
#[derive(Clone, Debug, Default)]
pub struct Form {
    pub props: Vec<FormProp>,
    pub sections: Vec<Section>,
    by_key: HashMap<String, usize>,
    /// Part and column names of the rows made of parts or columns, which the filter also finds them by.
    names: HashMap<usize, Vec<String>>,
}

impl Form {
    /// The form for an asset of `schema` (already arranged for it) holding `own`. Properties are grouped by section in
    /// the order sections first appear (as C#'s `GroupBy`); keys the schema lacks follow in "Other", sorted ignoring
    /// case. Without a schema every key is a text row in "Properties".
    #[allow(dead_code, reason = "the form tests build forms without extensions")]
    pub fn build(schema: Option<&AssetSchema>, own: &Values) -> Form {
        Form::build_with(schema, own, &[])
    }

    /// [`Form::build`] with the type's extensions: their sections go after the deffile's and before "Other"
    /// (AP-EXT-09), never as a matrix (AP-MTX-02).
    pub fn build_with(schema: Option<&AssetSchema>, own: &Values, extensions: &[ap_ext::ExtensionSchema]) -> Form {
        let mut form = Form::default();
        let Some(schema) = schema else {
            let mut keys: Vec<(&str, &String)> = own.iter().collect();
            keys.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(a.0, b.0));
            let defs = keys.into_iter().map(|(k, v)| {
                extra_def(k, v, PROPERTIES, "Raw GDT property (no schema registered for this asset type).")
            });
            form.push_section(PROPERTIES, defs.collect(), true);
            return form;
        };
        let mut order: Vec<String> = Vec::new();
        let mut groups: HashMap<String, Vec<PropertyDef>> = HashMap::new();
        for def in &schema.properties {
            let mut def = def.clone();
            if def.label.is_empty() {
                def.label = prettify(&def.key);
            }
            if !groups.contains_key(&def.category) {
                order.push(def.category.clone());
            }
            groups.entry(def.category.clone()).or_default().push(def);
        }
        for name in order {
            let defs = groups.remove(&name).unwrap_or_default();
            form.push_section(&name, defs, false);
        }
        for (x, ext) in extensions.iter().enumerate() {
            let search = format!("{} {} {}", ext.id(), ext.id().replace(['-', '_'], " "), ext.manifest.title);
            for section in &ext.sections {
                let items: Vec<(PropertyDef, bool, Vec<String>)> = section
                    .items()
                    .into_iter()
                    .map(|item| (item.def().clone(), matches!(item, ap_ext::Item::List(_)), item_names(item)))
                    .collect();
                form.push_extension_section(&section.title, items, x, ext.id(), &search, section.collapsed_unless_set);
            }
        }
        let mut extras: Vec<(&str, &String)> = own.iter().filter(|(k, _)| schema.find(k).is_none()).collect();
        extras.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(a.0, b.0));
        if !extras.is_empty() {
            let defs = extras
                .into_iter()
                .map(|(k, v)| {
                    extra_def(k, v, OTHER, "Asset property present in the GDT but not defined by this type's schema.")
                })
                .collect();
            form.push_section(OTHER, defs, true);
        }
        form
    }

    fn push_extension_section(
        &mut self,
        name: &str,
        items: Vec<(PropertyDef, bool, Vec<String>)>,
        schema: usize,
        id: &str,
        search: &str,
        collapsible: bool,
    ) {
        let section = self.sections.len();
        let mut props = Vec::with_capacity(items.len());
        for (def, list, names) in items {
            let i = self.props.len();
            self.by_key.entry(fold_key(&def.key).into_owned()).or_insert(i);
            self.props.push(FormProp { def, section, extra: false, ext: Some(ExtSlot { schema, list }) });
            if !names.is_empty() {
                self.names.insert(i, names);
            }
            props.push(i);
        }
        self.sections.push(Section {
            name: name.to_owned(),
            props,
            grid: None,
            search: Some(search.to_owned()),
            extension: Some(id.to_owned()),
            collapsible,
        });
    }

    /// The part or column names the filter also finds row `i` by.
    pub fn names(&self, i: usize) -> &[String] {
        self.names.get(&i).map_or(&[], Vec::as_slice)
    }

    fn push_section(&mut self, name: &str, defs: Vec<PropertyDef>, extra: bool) {
        let section = self.sections.len();
        let grid = (!extra && defs.len() <= MATRIX_MAX_ROWS).then(|| key_grid::detect(name, &defs)).flatten();
        let mut props = Vec::with_capacity(defs.len());
        for def in defs {
            let i = self.props.len();
            self.by_key.entry(fold_key(&def.key).into_owned()).or_insert(i);
            self.props.push(FormProp { def, section, extra, ext: None });
            props.push(i);
        }
        self.sections.push(Section {
            name: name.to_owned(),
            props,
            grid,
            search: None,
            extension: None,
            collapsible: false,
        });
    }

    /// The property with `key`, ignoring case.
    pub fn find(&self, key: &str) -> Option<usize> {
        self.by_key.get(fold_key(key).as_ref()).copied()
    }
}

/// A row of parts or columns by those names (the filter finds the row by them): a field's parts by label and key, a
/// table's shown columns by label, and its stored columns that aren't hidden by name.
fn item_names(item: ap_ext::Item<'_>) -> Vec<String> {
    match item {
        ap_ext::Item::Field(f) => f.parts.iter().flatten().flat_map(|p| [p.label.clone(), p.key.clone()]).collect(),
        ap_ext::Item::List(l) => l
            .display_columns()
            .iter()
            .map(|&c| l.display_def(c).label.clone())
            .chain(l.columns.iter().filter(|c| !c.hidden).map(|c| c.name.clone()))
            .collect(),
    }
}

fn extra_def(key: &str, value: &str, section: &str, description: &str) -> PropertyDef {
    let mut def = PropertyDef::new(key, &prettify(key), section, PropertyKind::Text, description);
    // The value at open stands in for a default, so "changed" still means this session's edits.
    def.default = value.to_owned();
    def
}

/// A key as a label (AP-EDT-11): first letter upper, a space before each capital that follows a non-capital and before
/// each run of digits, `_` as a space (`fooBarBaz2` → "Foo Bar Baz 2").
pub fn prettify(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 4);
    let mut prev: Option<char> = None;
    for c in key.chars() {
        let c = if c == '_' { ' ' } else { c };
        match prev {
            None => out.extend(c.to_uppercase()),
            Some(p) => {
                let gap = (c.is_uppercase() && !p.is_uppercase() && p != ' ')
                    || (c.is_ascii_digit() && !p.is_ascii_digit() && p != ' ');
                if gap {
                    out.push(' ');
                }
                out.push(c);
            }
        }
        prev = Some(c);
    }
    out
}

/// One property's state for the asset now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PropState {
    /// What the field shows: the asset's own value, else the one it inherits, else the default.
    pub value: String,
    /// The asset holds the key itself.
    pub own: bool,
    /// What the parent chain gives the key (`None`: no parent value).
    pub parent: Option<String>,
    /// Changed this session: what it showed before (the struck-through value, "Undo change (was X)").
    pub was: Option<String>,
    pub problem: Option<String>,
    /// The deffile hides it for this asset's values: never shown, counts no problem.
    pub hidden: bool,
    /// The deffile shows it but won't let it be edited.
    pub disabled: bool,
    /// A choice's options for this asset, and their labels, when the deffile gives its own.
    pub options: Option<Vec<String>>,
    pub labels: Option<Vec<String>>,
}

impl PropState {
    /// The asset (or its parent) holds a non-empty value: the Set view lists it (AP-EDT-19).
    pub fn held(&self, own_value: Option<&str>) -> bool {
        own_value.is_some_and(|v| !v.is_empty()) || self.parent.as_deref().is_some_and(|v| !v.is_empty())
    }

    /// The value differs from the parent's (AP-PROP-40).
    pub fn overrides(&self) -> bool {
        self.parent.as_deref().is_some_and(|p| !ap_model::record::values_equal(&self.value, p))
    }

    /// The value just follows the parent chain: drawn quietly.
    pub fn inherited(&self) -> bool {
        self.parent.is_some() && !self.overrides()
    }
}

/// What a state is computed from, besides the property.
pub struct StateInputs<'a> {
    pub own: Option<&'a str>,
    pub parent: Option<&'a str>,
    pub change: Option<&'a KeyChange>,
    /// What the field showed before an edit that removed or added the key (the unowned value at the baseline).
    pub unowned: &'a str,
    pub rule: Option<&'a PropertyRule>,
}

/// The validator as the form calls it: a property, its value and the options offered → its problem.
pub type Check<'a> = dyn Fn(&PropertyDef, &str, Option<&[String]>) -> Option<String> + 'a;

/// `prop`'s state from `inputs`.
pub fn state_of(prop: &FormProp, inputs: &StateInputs<'_>, check: &Check<'_>) -> PropState {
    let def = &prop.def;
    let value = inputs.own.or(inputs.parent).unwrap_or(def.default.as_str()).to_owned();
    let hidden = match inputs.rule {
        Some(r) => !r.visible,
        None => !def.default_visible && inputs.own.is_none() && !prop.extra,
    };
    let (options, labels) = match inputs.rule {
        Some(r) if def.kind == PropertyKind::Choice && r.choices.is_some() => {
            (r.choices.clone(), r.choice_labels.clone())
        }
        _ => (None, None),
    };
    let problem = if hidden { None } else { check(def, &value, options.as_deref()) };
    let was = inputs.change.map(|c| c.was.clone().unwrap_or_else(|| inputs.unowned.to_owned()));
    PropState {
        value,
        own: inputs.own.is_some(),
        parent: inputs.parent.map(str::to_owned),
        was,
        problem,
        hidden,
        disabled: inputs.rule.is_some_and(|r| !r.enabled),
        options,
        labels,
    }
}

/// A choice's options as the dropdown lists them (AP-PROP-49): the deffile's for this asset (else the schema's), the
/// current value appended when it's missing, or replacing an option it matches only by case. Returns the options
/// (value, label) and the current one's index.
pub fn choice_options(def: &PropertyDef, state: &PropState) -> (Vec<(String, String)>, Option<usize>) {
    let values = state.options.as_ref().unwrap_or(&def.choices);
    let labels = state.options.as_ref().map_or(def.choice_labels.as_ref(), |_| state.labels.as_ref());
    let mut out: Vec<(String, String)> = values
        .iter()
        .enumerate()
        .map(|(i, v)| (v.clone(), labels.and_then(|l| l.get(i)).cloned().unwrap_or_else(|| v.clone())))
        .collect();
    let current = &state.value;
    if current.is_empty() {
        return (out, None);
    }
    if let Some(i) = out.iter().position(|(v, _)| v == current) {
        return (out, Some(i));
    }
    if let Some(i) = out.iter().position(|(v, _)| eq_ignore_case(v, current)) {
        let label = if out[i].1 == out[i].0 { current.clone() } else { out[i].1.clone() };
        out[i] = (current.clone(), label);
        return (out, Some(i));
    }
    let shown =
        if labels.is_some() && !def.extension.is_empty() { format!("custom: {current}") } else { current.clone() };
    out.push((current.clone(), shown));
    let last = out.len() - 1;
    (out, Some(last))
}

/// Whether property `i` shows in `view` with `query` (lower case) typed in the filter (AP-EDT-18..20). `revealed`
/// keeps a row brought into the Set view by hand. An extension section the filter names passes all its rows.
pub fn passes(
    form: &Form,
    i: usize,
    st: &PropState,
    own_value: Option<&str>,
    view: View,
    query: &str,
    revealed: bool,
) -> bool {
    if st.hidden {
        return false;
    }
    let in_view = match view {
        View::All => true,
        View::Set => st.held(own_value) || revealed,
        View::Changed => st.was.is_some(),
        View::Problems => st.problem.is_some(),
        View::Overrides => st.overrides(),
    };
    in_view && matches_row(form, i, st, query_for(form, i, query))
}

/// The filter text row `i` is held to: none when the filter names its extension section.
pub fn query_for<'a>(form: &Form, i: usize, query: &'a str) -> &'a str {
    if form.sections.get(form.props[i].section).is_some_and(|s| s.title_matches(query)) { "" } else { query }
}

/// The filter matches the label, the key or the raw value, ignoring case; a vector component also by its part name and
/// a choice by its label.
pub fn matches(prop: &FormProp, st: &PropState, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let has = |s: &str| s.to_lowercase().contains(query);
    has(&prop.def.label)
        || has(&prop.def.key)
        || has(&st.value)
        || prop.def.vector_part.as_deref().is_some_and(has)
        || (prop.def.kind == PropertyKind::Choice
            && prop.def.choice_labels.is_some()
            && !st.value.is_empty()
            && has(&prop.def.choice_label(&st.value)))
}

/// [`matches`] for row `i` of `form`, which also finds a row of parts or columns by their names.
pub fn matches_row(form: &Form, i: usize, st: &PropState, query: &str) -> bool {
    matches(&form.props[i], st, query)
        || (!query.is_empty() && form.names(i).iter().any(|n| n.to_lowercase().contains(query)))
}

/// An edit in the Set view: the row stays listed while the edit left it holding nothing (a cleared value), and goes at
/// the next refresh of the view; one that holds a value is listed by holding it (AP-EDT-19).
pub fn keeps_in_set(view: View, held: bool) -> bool {
    view == View::Set && !held
}

/// One line of the form.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Line {
    Section(usize),
    /// A sub-section's title, before its first row (AP-EDT-15).
    Subgroup(String),
    Prop(usize),
    /// A vector's components on one row (AP-EDT-16).
    Vector(Vec<usize>),
    /// A section's grid of keys (AP-MTX-03), before its other rows.
    Matrix(usize),
    /// A deffile button group (AP-EDT-14): an index into the editor's groups.
    Buttons(usize),
    /// An extension's off line with Turn on, leading the form (AP-EXT-08): an index into the editor's off lines.
    Off(usize),
    /// A notice under an extension section's header (AP-EXT-08): the form section and the notice's place in it.
    Notice(usize, usize),
}

/// What decides which lines show.
pub struct Filter<'a> {
    pub view: View,
    /// Lower case, trimmed.
    pub query: &'a str,
    pub revealed: &'a HashSet<usize>,
    /// Rows that stay whatever the filter says (the row just edited, AP-EDT-21).
    pub sticky: &'a HashSet<usize>,
    /// Sections shown as a list although they have a grid.
    pub as_list: &'a HashSet<usize>,
    /// Each deffile button group's section and the property it sits above (`None`: at the section's end).
    pub buttons: &'a [(usize, Option<usize>)],
    /// Extension sections folded to their heading (`collapsedUnlessSet` with nothing set, AP-EDT-23).
    pub folded: &'a HashSet<usize>,
    /// The Surface filter is on: only a material's surface rows (surface.rs) on top of the view and the query.
    pub surface: bool,
}

/// The form's lines for `filter`: each section with a row to show, its heading, sub-section titles and rows, vectors
/// on one row, and its matrix in the All and Set views with no filter.
pub fn lines(
    form: &Form,
    states: &[PropState],
    own: &dyn Fn(usize) -> Option<String>,
    filter: &Filter<'_>,
) -> Vec<Line> {
    let shows = |i: usize| {
        filter.sticky.contains(&i)
            || ((!filter.surface || super::surface::is_surface(&form.props[i].def))
                && passes(form, i, &states[i], own(i).as_deref(), filter.view, filter.query, filter.revealed.contains(&i)))
    };
    let matrix_view = matches!(filter.view, View::All | View::Set) && filter.query.is_empty() && !filter.surface;
    let mut out = Vec::new();
    for (s, section) in form.sections.iter().enumerate() {
        let grid = section.grid.as_ref().filter(|_| matrix_view && !filter.as_list.contains(&s));
        let in_grid: HashSet<usize> = grid
            .map(|g| section.props.iter().copied().filter(|&i| grid_has(g, &form.props[i].def.key)).collect())
            .unwrap_or_default();
        let mut body = Vec::new();
        if grid.is_some() && section.props.iter().any(|&i| in_grid.contains(&i) && !states[i].hidden) {
            body.push(Line::Matrix(s));
        }
        let mut subgroup = "";
        let mut k = 0;
        // Button groups wait for the row they sit above (shown or not), then land right before the next row shown.
        let mut pending: Vec<usize> = Vec::new();
        let mut placed: HashSet<usize> = HashSet::new();
        while k < section.props.len() {
            let i = section.props[k];
            let def = &form.props[i].def;
            let run_end = vector_run(form, section, k);
            let run: Vec<usize> = section.props[k..run_end].to_vec();
            k = run_end;
            for (g, (gs, anchor)) in filter.buttons.iter().enumerate() {
                if *gs == s && anchor.is_some_and(|a| run.contains(&a)) {
                    pending.push(g);
                    placed.insert(g);
                }
            }
            if run.iter().all(|i| in_grid.contains(i)) || !run.iter().any(|&i| shows(i)) {
                continue;
            }
            if def.subgroup != subgroup {
                subgroup = &def.subgroup;
                if !subgroup.is_empty() {
                    body.push(Line::Subgroup(subgroup.to_owned()));
                }
            }
            body.extend(pending.drain(..).map(Line::Buttons));
            body.push(if run.len() > 1 {
                Line::Vector(run.into_iter().filter(|&i| !states[i].hidden).collect())
            } else {
                Line::Prop(i)
            });
        }
        // The ones left sit at the section's end.
        body.extend(pending.drain(..).map(Line::Buttons));
        for (g, (gs, _)) in filter.buttons.iter().enumerate() {
            if *gs == s && !placed.contains(&g) {
                body.push(Line::Buttons(g));
            }
        }
        // Buttons show in the All view only, and under a filter only beside rows that match it.
        let has_rows = body.iter().any(|l| !matches!(l, Line::Buttons(_)));
        if filter.view != View::All || ((!filter.query.is_empty() || filter.surface) && !has_rows) {
            body.retain(|l| !matches!(l, Line::Buttons(_)));
        }
        if !body.is_empty() {
            out.push(Line::Section(s));
            // Folded only in the plain form: a filter or another view shows every row it finds.
            let folded =
                filter.folded.contains(&s) && filter.query.is_empty() && !filter.surface && filter.view == View::All;
            if !folded {
                out.extend(body);
            }
        }
    }
    out
}

/// The sections the rail lists, in its order (AP-EDT-23): those the deffile shows something in for the asset now (a
/// row, or a button group, `button_sections`), extensions' first. One a view or filter empties is still listed.
pub fn rail_sections(form: &Form, states: &[PropState], button_sections: &[usize]) -> Vec<usize> {
    let applies = |s: usize| {
        form.sections[s].props.iter().any(|&i| !states[i].hidden) || button_sections.contains(&s)
    };
    let (ext, plain): (Vec<usize>, Vec<usize>) =
        (0..form.sections.len()).partition(|&s| form.sections[s].extension.is_some());
    ext.into_iter().chain(plain).filter(|&s| applies(s)).collect()
}

/// The section whose heading is at or above line `top`, the first in view: the rail marks it current. With lines
/// above the first heading (an extension's banner), the first section is current, so the rail always marks one.
pub fn current_section(lines: &[Line], top: usize) -> Option<usize> {
    let section = |l: &Line| if let Line::Section(s) = l { Some(*s) } else { None };
    lines.iter().take(top + 1).rev().find_map(section).or_else(|| lines.iter().find_map(section))
}

/// How many rows of section `s` hold a value, the asset's own or inherited (a folding section's "N set").
pub fn set_count(form: &Form, states: &[PropState], own: &dyn Fn(usize) -> Option<String>, s: usize) -> usize {
    form.sections[s].props.iter().filter(|&&i| !states[i].hidden && states[i].held(own(i).as_deref())).count()
}

/// A folding section's status on its header: what was changed, else what is set, else that all is default.
pub fn fold_status(changed: usize, held: usize) -> String {
    match (changed, held) {
        (0, 0) => "all default".to_owned(),
        (0, n) => format!("{n} set"),
        (n, _) => format!("{n} changed"),
    }
}

/// The matrix switch's tooltip (AP-PROP-28).
pub const MATRIX_TOGGLE_TIP: &str = "The keys of this section are a grid of two names";

/// A section with a grid offers the one switch between matrix and list in the plain form (no filter; All or Set).
pub fn matrix_toggle(has_grid: bool, view: View, query: &str, as_list: bool) -> Option<&'static str> {
    (has_grid && matches!(view, View::All | View::Set) && query.is_empty())
        .then_some(if as_list { "Show as matrix" } else { "Show as list" })
}

/// Above this many separate runs a splice costs more than relisting outright (C# `MaxSpliceRuns`).
pub const MAX_SPLICE_RUNS: usize = 24;

/// How the list gets from `before` to `after` (AP-EDT-32).
#[derive(Debug, PartialEq, Eq)]
pub enum Splice {
    Same,
    /// Too many runs (or nothing to keep): the list starts over.
    Reset,
    /// `(start, end, count)`: `before[start..end]` is replaced by `count` new lines, last run first, so each run's
    /// start is still where it was in `before`.
    Runs(Vec<(usize, usize, usize)>),
}

/// The runs that differ between two lists of lines, which are subsequences of one form order: the lines kept are a
/// longest increasing match, so those keep their realized rows and everything between is one run.
pub fn splice_plan(before: &[Line], after: &[Line]) -> Splice {
    if before == after {
        return Splice::Same;
    }
    let mut at: HashMap<&Line, Vec<usize>> = HashMap::new();
    for (j, l) in after.iter().enumerate().rev() {
        at.entry(l).or_default().push(j);
    }
    // Each before line's next unused place in `after`, then the longest increasing run of those places.
    let places: Vec<Option<usize>> = before
        .iter()
        .map(|l| at.get_mut(l).and_then(|v| v.pop()))
        .collect();
    let mut tails: Vec<(usize, usize)> = Vec::new(); // (place, before index) of the best chain's ends
    let mut back: Vec<Option<usize>> = vec![None; before.len()];
    for (i, p) in places.iter().enumerate() {
        let Some(p) = *p else { continue };
        let k = tails.partition_point(|&(q, _)| q < p);
        back[i] = k.checked_sub(1).map(|k| tails[k].1);
        if k == tails.len() {
            tails.push((p, i));
        } else {
            tails[k] = (p, i);
        }
    }
    let mut kept: Vec<(usize, usize)> = Vec::new(); // (before, after)
    let mut cur = tails.last().map(|t| t.1);
    while let Some(i) = cur {
        kept.push((i, places[i].unwrap_or_default()));
        cur = back[i];
    }
    kept.reverse();
    let mut runs = Vec::new();
    let (mut bi, mut aj) = (0, 0);
    for (i, j) in kept.into_iter().chain(std::iter::once((before.len(), after.len()))) {
        if i > bi || j > aj {
            runs.push((bi, i, j - aj));
        }
        bi = i + 1;
        aj = j + 1;
    }
    if runs.len() > MAX_SPLICE_RUNS {
        return Splice::Reset;
    }
    runs.reverse();
    Splice::Runs(runs)
}

/// ↓ or ↑ from line `from` to the next row to put the keyboard in: the next property line, or the same component of
/// the next vector (a vector's boxes are walked with Tab, so the arrow leaves it). `skip` refuses a property (a
/// record table, a disabled row). Returns the line and the property.
pub fn walk_target(
    lines: &[Line],
    from: usize,
    component: usize,
    down: bool,
    skip: &dyn Fn(usize) -> bool,
) -> Option<(usize, usize)> {
    let mut k = from;
    loop {
        k = if down { k + 1 } else { k.wrapping_sub(1) };
        let target = match lines.get(k)? {
            Line::Prop(p) => Some(*p),
            Line::Vector(parts) => parts.get(component).or(parts.last()).copied(),
            _ => None,
        };
        if let Some(p) = target.filter(|&p| !skip(p)) {
            return Some((k, p));
        }
    }
}

/// Where the vector starting at `k` in `section` ends: consecutive number rows naming the same vector (one row when
/// `k` isn't a vector component).
fn vector_run(form: &Form, section: &Section, k: usize) -> usize {
    let first = &form.props[section.props[k]].def;
    let Some(key) = first.vector_key.as_deref().filter(|_| first.kind == PropertyKind::Number) else { return k + 1 };
    let mut end = k + 1;
    while end < section.props.len() {
        let d = &form.props[section.props[end]].def;
        if d.kind != PropertyKind::Number || d.vector_key.as_deref() != Some(key) {
            break;
        }
        end += 1;
    }
    end
}

fn grid_has(grid: &KeyGrid, key: &str) -> bool {
    (0..grid.rows.len())
        .any(|r| (0..grid.columns.len()).any(|c| grid.key(r, c).is_some_and(|k| eq_ignore_case(k, key))))
}

/// The view tabs' counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub all: usize,
    pub set: usize,
    pub changed: usize,
    pub problems: usize,
    pub overrides: usize,
}

impl Counts {
    pub fn of(view: View, counts: &Counts) -> usize {
        match view {
            View::All => counts.all,
            View::Set => counts.set,
            View::Changed => counts.changed,
            View::Problems => counts.problems,
            View::Overrides => counts.overrides,
        }
    }
}

pub fn counts(states: &[PropState], own: &dyn Fn(usize) -> Option<String>) -> Counts {
    let mut c = Counts::default();
    for (i, st) in states.iter().enumerate() {
        if st.was.is_some() {
            c.changed += 1;
        }
        if st.hidden {
            continue;
        }
        c.all += 1;
        c.set += usize::from(st.held(own(i).as_deref()));
        c.problems += usize::from(st.problem.is_some());
        c.overrides += usize::from(st.overrides());
    }
    c
}

/// What the form says when it lists nothing (AP-EDT-22). `hidden_matches`: properties the deffile hides that the
/// filter would otherwise show.
pub fn empty_text(view: View, query: &str, hidden_matches: usize) -> String {
    let note = match hidden_matches {
        0 => String::new(),
        1 => " 1 hidden property matches: this type's deffile hides it for the asset's current values.".to_owned(),
        n => format!(
            " {} hidden properties match: this type's deffile hides them for the asset's current values.",
            ap_model::query::group_thousands(n)
        ),
    };
    if !query.is_empty() {
        return format!("No properties match the filter.{note}");
    }
    match view {
        View::Changed => "Nothing changed on this asset yet in this session.".to_owned(),
        View::Problems => "No validation problems on this asset.".to_owned(),
        View::Overrides => "This asset overrides nothing: every value comes from its parent.".to_owned(),
        View::Set => "Nothing is set on this asset yet. Add a property, or switch to All.".to_owned(),
        View::All => format!("This type's deffile shows no properties for this asset.{note}"),
    }
}

/// When a filtered view finds nothing for a query, what it says above its Search all properties button: the query is
/// kept, and the button widens the view to All (and turns the Surface filter off). `None` when there's nothing to widen
/// (no query, the plain All view, or rows found).
pub fn search_all_offer(view: View, surface: bool, query: &str, shown: usize) -> Option<String> {
    if query.is_empty() || shown > 0 || (view == View::All && !surface) {
        return None;
    }
    let what = if surface { "surface properties" } else { "properties" };
    let place = if view == View::All { String::new() } else { format!(" in {}", view.name()) };
    Some(format!("No {what} match “{query}”{place}."))
}

/// How many rows of section `s` the query finds (shown ones only), for its heading's "N matches"; 0 with no query.
pub fn match_count(form: &Form, states: &[PropState], s: usize, query: &str) -> usize {
    if query.is_empty() {
        return 0;
    }
    form.sections.get(s).map_or(0, |section| {
        section
            .props
            .iter()
            .filter(|&&i| !states[i].hidden && !query_for(form, i, query).is_empty() && matches_row(form, i, &states[i], query))
            .count()
    })
}

/// A section heading's detail: what the query finds in it, then what changed ("2 matches · 1 changed").
pub fn heading_detail(matches: usize, changed: usize) -> String {
    let found = match matches {
        0 => None,
        1 => Some("1 match".to_owned()),
        n => Some(format!("{n} matches")),
    };
    let changed = (changed > 0).then(|| format!("{changed} changed"));
    found.into_iter().chain(changed).collect::<Vec<_>>().join(" · ")
}

/// A value as a row's marks write it: `(empty)` for nothing, so a change from or to nothing still reads.
pub fn shown_value(value: &str) -> String {
    if value.trim().is_empty() { "(empty)".to_owned() } else { value.to_owned() }
}

/// The row menu's entry that puts one property back as it was when the session began.
pub fn undo_entry(name: &str, was: &str) -> String {
    format!("Undo change to {name} (was {})", shown_value(was))
}

/// The row menu's entry that gives one property back to its parent.
pub fn parent_entry(name: &str, parent: &str) -> String {
    format!("Use parent’s {name} ({})", shown_value(parent))
}

/// The Add property list (AP-PROP-30): rows not held, revealed or hidden, in form order, each with where it sits
/// ("LODs · LOD 1"), matching `query` (lower case).
pub fn unset_rows(
    form: &Form,
    states: &[PropState],
    own: &dyn Fn(usize) -> Option<String>,
    revealed: &HashSet<usize>,
    query: &str,
) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for section in &form.sections {
        for &i in &section.props {
            let st = &states[i];
            if st.held(own(i).as_deref()) || revealed.contains(&i) || st.hidden || !matches(&form.props[i], st, query) {
                continue;
            }
            let sub = &form.props[i].def.subgroup;
            let place = if sub.is_empty() { section.name.clone() } else { format!("{} · {sub}", section.name) };
            out.push((i, place));
        }
    }
    out
}

/// The Add property list's empty text.
pub fn unset_empty_text(query: &str) -> &'static str {
    if query.is_empty() { "Every property already has a value." } else { "No property without a value matches." }
}

/// The number editor's range line, "Range min – max", bounds in plain `0.###` with no thousands separators (AP-PROP-44).
pub fn number_range_hint(def: &PropertyDef) -> Option<String> {
    def.has_range().then(|| format!("Range {} – {}", format_range_bound(def.min), format_range_bound(def.max)))
}

/// The tooltip's last paragraph for an extension's row: whose it is and the keys it is saved under (AP-PROP-37); a
/// table's `#` becomes numbered keys.
pub fn extension_note(def: &PropertyDef) -> Option<String> {
    if def.extension.is_empty() {
        return None;
    }
    let stored = match def.key.strip_suffix('#') {
        Some(stem) => format!("{stem}1, {stem}2…"),
        None => def.key.clone(),
    };
    Some(format!("From the {} extension. Saved as {stored} in the .gdtx beside the GDT.", def.extension))
}

/// A vector's default line: every part's default, `(empty)` for one with none, space-separated (AP-PROP-73).
pub fn vector_default<'a>(defs: impl IntoIterator<Item = &'a PropertyDef>) -> String {
    defs.into_iter()
        .map(|d| if d.default.is_empty() { "(empty)" } else { d.default.as_str() })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What the status line says after Ctrl+Z or Ctrl+Y (AP-UNDO-06): one value by its label ("Undid Damage: 50"; no
/// value reads as the default, empty as "(empty)"), several as a count.
pub fn history_text(undone: bool, changes: &[(String, Option<String>, String)], asset: &str) -> String {
    let verb = if undone { "Undid" } else { "Redid" };
    match changes {
        [(label, value, default)] => {
            let shown = value.clone().unwrap_or_else(|| default.clone());
            let shown = if shown.is_empty() { "(empty)".to_owned() } else { shown };
            format!("{verb} {label}: {shown}")
        }
        many => format!("{verb} {} values on {asset}", many.len()),
    }
}

/// What the status line says after Undo all changes (AP-UNDO-07).
pub fn undo_all_text(n: usize, asset: &str) -> String {
    format!("Undid {n} {} to {asset}. Ctrl+Z brings them back.", if n == 1 { "change" } else { "changes" })
}

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;
