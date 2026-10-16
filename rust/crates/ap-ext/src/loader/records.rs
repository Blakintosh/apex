//! Record lists (`"key": "wtKick#"`): their columns, row checks, unique columns and combined columns.

use ap_gdf::PropertyKind;
use ap_gdf::ci::{CiSet, eq_ignore_case};

use super::fields::{def, scalar};
use super::{Reader, unnumbered};
use crate::json::Node;
use crate::manifest::{Check, Column, Combine, RecordList};
use crate::rule::Rule;
use crate::text::{displayable, is_key};

const COLUMN_KINDS: &[&str] = &["number", "toggle", "choice", "text", "anim"];

impl Reader<'_> {
    pub(super) fn record_list(&mut self, r: &Node<'_>, id: &str, section: &str) -> Option<RecordList> {
        if !r.is_object() {
            self.skip(format!("a record list in {section} ({}) isn't an object, so it was left out.", r.short()));
            return None;
        }
        let pattern = r.get("key").and_then(Node::as_str).filter(|p| p.ends_with('#') && is_key(&p[..p.len() - 1]));
        let Some(pattern) = pattern.map(str::to_owned) else {
            self.skip(format!(
                "a record list in {section} has no key, or one that isn't a key name ending in # (wtKick#), so it \
                 was left out."
            ));
            return None;
        };
        let stem = pattern[..pattern.len() - 1].to_owned();
        // wtA# and wtA1# would both own wtA12.
        if self.lists.contains(&stem)
            || unnumbered(&stem).any(|s| self.lists.contains(s))
            || self.list_stems_numbered.contains(&stem)
            || self.keys_numbered.contains(&stem)
        {
            self.skip(format!("{pattern}'s keys are also another field's or record list's, so it was left out."));
            return None;
        }
        self.repeats(r, &pattern);
        const KNOWN: &[&str] =
            &["key", "label", "description", "max", "columns", "checks", "unique", "visibleWhen", "combine", "after"];
        self.unknown(r, KNOWN, |m| format!("{pattern}: Apex doesn't know the member '{m}', so it was ignored."));
        let after = self.string(r, "after", &pattern);

        let mut max_rows = None;
        if let Some(m) = r.get_set("max") {
            match m.as_i32().filter(|&n| n > 0) {
                Some(n) => max_rows = usize::try_from(n).ok(),
                None => self.note(format!("{pattern}'s max isn't a whole number above 0, so it has no row limit.")),
            }
        }

        let Some(column_nodes) = r.get("columns").and_then(Node::as_array) else {
            self.skip(format!("{pattern} has no columns list, so it was left out."));
            return None;
        };
        let mut columns: Vec<Column> = Vec::new();
        for c in column_nodes {
            if let Some(column) = self.column(c, id, section, &pattern, &columns) {
                columns.push(column);
            }
        }
        if !columns.iter().any(|c| !c.named) {
            self.skip(format!("{pattern} has no usable positional column, so it was left out."));
            return None;
        }

        let mut names = CiSet::new();
        for c in &columns {
            names.add(&c.name);
        }
        let checks = self.checks(r, &pattern, &names);
        let unique = self.unique(r, &pattern, &columns);
        let mut combines: Vec<Combine> = Vec::new();
        if let Some(c) = r.get("combine") {
            match c.as_array() {
                None => self.note(format!("{pattern}'s combine isn't a list, so its columns show as they are.")),
                Some(items) => {
                    for item in items {
                        if let Some(combine) = self.combine(item, id, section, &pattern, &columns, &combines) {
                            combines.push(combine);
                        }
                    }
                }
            }
        }
        let label = self.label(r, &pattern).unwrap_or_else(|| pattern.clone());
        let description = self.description(r, &pattern).unwrap_or_default();
        let list_def = def(&pattern, &label, section, PropertyKind::Text, &description, id);
        let rule = self.rule(r, &format!("{pattern}'s visibleWhen"), "it always shows");
        let list = RecordList {
            def: list_def,
            base: stem.clone(),
            max_rows,
            columns,
            checks,
            unique,
            rule,
            after,
            combines,
            display: Vec::new(),
        }
        .finish();
        self.lists.insert(&stem, pattern.clone());
        for s in unnumbered(&stem) {
            self.list_stems_numbered.add(s);
        }
        Some(list)
    }

    fn unique(&mut self, r: &Node<'_>, pattern: &str, columns: &[Column]) -> Vec<usize> {
        let mut unique = Vec::new();
        let Some(u) = r.get("unique") else { return unique };
        let Some(items) = u.as_array() else {
            self.note(format!("{pattern}'s unique isn't a list of column names, so it was ignored."));
            return unique;
        };
        for item in items {
            match item.as_str().and_then(|n| columns.iter().position(|c| eq_ignore_case(&c.name, n))) {
                Some(i) => unique.push(i),
                None => self.note(format!(
                    "{pattern}'s unique names {}, which isn't one of its columns, so it was ignored.",
                    item.short()
                )),
            }
        }
        unique
    }

    fn checks(&mut self, r: &Node<'_>, pattern: &str, names: &CiSet) -> Vec<Check> {
        let mut checks = Vec::new();
        let Some(c) = r.get("checks") else { return checks };
        let Some(items) = c.as_array() else {
            self.note(format!("{pattern}'s checks isn't a list, so it has none."));
            return checks;
        };
        for c in items {
            let when = c.is_object().then(|| c.get("when").and_then(Node::as_str)).flatten();
            let message = c.get("message").and_then(Node::as_str).filter(|m| !m.is_empty());
            let (Some(when), Some(message)) = (when, message) else {
                self.skip(format!(
                    "a check of {pattern} ({}) needs a when rule and a message, so it was left out.",
                    c.short()
                ));
                continue;
            };
            let rule = match Rule::parse(when) {
                Ok(rule) => rule,
                Err(error) => {
                    self.skip(format!("a check of {pattern} isn't valid ({error}), so it was left out."));
                    continue;
                }
            };
            let unread: Vec<String> = rule.keys().filter(|k| !names.contains(k)).map(str::to_owned).collect();
            for read in unread {
                self.note(format!(
                    "a check of {pattern} reads {read}, which isn't one of its columns, so it reads as empty."
                ));
            }
            checks.push(Check { rule, message: displayable(message, true) });
        }
        checks
    }

    fn column(&mut self, c: &Node<'_>, id: &str, section: &str, pattern: &str, columns: &[Column]) -> Option<Column> {
        if !c.is_object() {
            self.skip(format!("a column of {pattern} ({}) isn't an object, so it was left out.", c.short()));
            return None;
        }
        let Some(name) = c.get("name").and_then(Node::as_str).filter(|n| is_key(n)).map(str::to_owned) else {
            self.skip(format!(
                "a column of {pattern} has no name, or one that isn't a plain name, so it was left out."
            ));
            return None;
        };
        let place = format!("{pattern}.{name}");
        if columns.iter().any(|x| eq_ignore_case(&x.name, &name)) {
            self.skip(format!("{place} is declared twice; the second one was left out."));
            return None;
        }
        let Some(kind) = c.get("kind").and_then(Node::as_str).filter(|k| COLUMN_KINDS.contains(k)).map(str::to_owned)
        else {
            self.skip(format!("{place}'s kind isn't one of {}, so it was left out.", COLUMN_KINDS.join(", ")));
            return None;
        };
        self.repeats(c, &place);
        const KNOWN: &[&str] = &[
            "name",
            "kind",
            "label",
            "description",
            "default",
            "min",
            "max",
            "step",
            "integer",
            "choices",
            "prefix",
            "named",
            "optional",
            "hidden",
        ];
        self.unknown(c, KNOWN, |m| format!("{place}: Apex doesn't know the member '{m}', so it was ignored."));
        let property_kind = match kind.as_str() {
            "number" => PropertyKind::Number,
            "toggle" => PropertyKind::Toggle,
            "choice" => PropertyKind::Choice,
            "anim" => PropertyKind::AssetRef,
            _ => PropertyKind::Text,
        };
        let label = self.label(c, &place).unwrap_or_else(|| name.clone());
        let description = self.description(c, &place).unwrap_or_default();
        let mut d = def(&name, &label, section, property_kind, &description, id);
        if let Some(value) = self.default(c, &place, &kind) {
            d.default = value;
        }
        match kind.as_str() {
            "number" => d = self.number(c, &place, d),
            "toggle" if !d.default.is_empty() && d.default != "0" && d.default != "1" => {
                self.note(format!("{place}'s default ({}) isn't 0 or 1, so it has none.", d.default));
                d.default.clear();
            }
            "choice" => d = self.choices(c, &place, d),
            "anim" => d.ref_type = "xanim".to_owned(),
            _ => {}
        }
        let mut prefix = self.string(c, "prefix", &place).unwrap_or_default();
        if prefix.contains(',') {
            self.note(format!("{place}'s prefix holds a comma, which would split the field, so it has none."));
            prefix.clear();
        }
        let named = self.boolean(c, "named", &place);
        if named && prefix.is_empty() {
            self.skip(format!("{place} is named but has no prefix to be found by, so it was left out."));
            return None;
        }
        let optional = self.boolean(c, "optional", &place);
        let after_optional = columns.iter().any(|x| x.optional && !x.named);
        if !named && !optional && after_optional {
            self.note(format!("{place} isn't optional but follows an optional column, so it is optional too."));
        }
        // A hidden column is written only as its default, so without one it would be an empty field nobody can fill.
        let mut hidden = self.boolean(c, "hidden", &place);
        if hidden && d.default.is_empty() {
            self.note(format!("{place} is hidden but has no default to write, so it shows."));
            hidden = false;
        }
        Some(Column { name, def: d, prefix, named, optional: optional || named || after_optional, hidden })
    }

    /// A `combine` entry. Anything wrong leaves the group out and its columns show as they are, so a mistake never
    /// hides a stored value.
    fn combine(
        &mut self,
        c: &Node<'_>,
        id: &str,
        section: &str,
        pattern: &str,
        columns: &[Column],
        taken: &[Combine],
    ) -> Option<Combine> {
        if !c.is_object() {
            self.skip(format!(
                "a combine of {pattern} ({}) isn't an object, so its columns show as they are.",
                c.short()
            ));
            return None;
        }
        self.repeats(c, &format!("a combine of {pattern}"));
        self.unknown(c, &["label", "description", "columns", "choices"], |m| {
            format!("a combine of {pattern}: Apex doesn't know the member '{m}', so it was ignored.")
        });
        let mut indexes: Vec<usize> = Vec::new();
        if let Some(cols) = c.get("columns").and_then(Node::as_array) {
            for n in cols {
                let at = n.as_str().and_then(|name| columns.iter().position(|x| eq_ignore_case(&x.name, name)));
                let Some(at) = at.filter(|a| !indexes.contains(a) && !taken.iter().any(|t| t.columns.contains(a)))
                else {
                    self.skip(format!(
                        "a combine of {pattern} names {}, which isn't one of its columns or is in another group, so \
                         its columns show as they are.",
                        n.short()
                    ));
                    return None;
                };
                if columns[at].hidden {
                    self.skip(format!(
                        "a combine of {pattern} names {}, a hidden column, so its columns show as they are.",
                        n.short()
                    ));
                    return None;
                }
                indexes.push(at);
            }
        }
        if indexes.is_empty() {
            self.skip(format!("a combine of {pattern} names no columns, so it was left out."));
            return None;
        }
        let names: Vec<&str> = indexes.iter().map(|&i| columns[i].name.as_str()).collect();
        let place = format!("{pattern}'s combine of {}", names.join(" and "));
        let Some(label) = self.label(c, &place) else {
            self.skip(format!("{place} has no label, so its columns show as they are."));
            return None;
        };
        let mut values: Vec<String> = Vec::new();
        let mut labels = Vec::new();
        if let Some(choices) = c.get("choices").and_then(Node::as_array) {
            for choice in choices {
                let items = choice
                    .is_object()
                    .then(|| choice.get("value").and_then(Node::as_array))
                    .flatten()
                    .filter(|v| v.len() == indexes.len());
                let label = if items.is_some() { self.label(choice, &place) } else { None };
                let fields: Option<Vec<String>> = items
                    .and_then(|v| v.iter().map(scalar).collect::<Option<Vec<String>>>())
                    .filter(|f| !f.iter().any(|x| x.contains(',')));
                let (Some(fields), Some(choice_label)) = (fields, label) else {
                    self.skip(format!(
                        "{place}: a choice ({}) needs a value with one entry per column (no commas) and a label, so \
                         its columns show as they are.",
                        choice.short()
                    ));
                    return None;
                };
                let value = fields.join(",");
                if values.iter().any(|v| eq_ignore_case(v, &value)) {
                    self.note(format!("{place} lists the value [{value}] twice; the first label is used."));
                    continue;
                }
                values.push(value);
                labels.push(choice_label);
            }
        }
        if values.is_empty() {
            self.skip(format!("{place} has no choices, so its columns show as they are."));
            return None;
        }
        // What empty columns mean, as one choice: shown as the dropdown's placeholder.
        let defaults: Vec<&str> = indexes.iter().map(|&i| columns[i].def.default.as_str()).collect();
        let description = self.description(c, &place).unwrap_or_default();
        let mut d = def(&names.join("+"), &label, section, PropertyKind::Choice, &description, id);
        d.choices = values;
        d.choice_labels = Some(labels);
        d.default = if defaults.iter().all(|x| !x.is_empty()) { defaults.join(",") } else { String::new() };
        Some(Combine { name: d.key.clone(), def: d, columns: indexes })
    }
}
