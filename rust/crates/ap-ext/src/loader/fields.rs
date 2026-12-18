//! Sections, flat fields and their parts, and what a field's members mean (kinds, defaults, ranges, choices).

use ap_gdf::ci::{CiSet, eq_ignore_case};
use ap_gdf::{PropertyDef, PropertyKind};

use super::{Reader, unnumbered};
use crate::json::{Node, Value};
use crate::manifest::{Field, Section};
use crate::text::{displayable, is_key, trim};

const KINDS: &[&str] = &["number", "toggle", "choice", "text", "assetRef", "anim"];
const PART_KINDS: &[&str] = &["number", "choice", "toggle", "text"];

pub(super) fn def(
    key: &str,
    label: &str,
    section: &str,
    kind: PropertyKind,
    description: &str,
    id: &str,
) -> PropertyDef {
    let mut d = PropertyDef::new(key, label, section, kind, description);
    d.extension = id.to_owned();
    d
}

/// A manifest whose enabledBy key has no field of its own gets one: the switch has to be somewhere the user can reach
/// it, and it leads the extension's first section.
pub(super) fn with_switch(mut sections: Vec<Section>, id: &str, key: &str) -> Vec<Section> {
    let title = sections.first().map_or_else(|| id.to_owned(), |s| s.title.clone());
    let mut d = def(
        key,
        "Enabled",
        &title,
        PropertyKind::Toggle,
        &format!(
            "Turns {id} on for this asset and the assets based on it. Off hides its settings; their values are kept."
        ),
        id,
    );
    d.default = "0".to_owned();
    let toggle = Field { def: d, rule: None, parts: None };
    match sections.first_mut() {
        None => sections.push(Section {
            title,
            rule: None,
            fields: vec![toggle],
            records: Vec::new(),
            collapsed_unless_set: false,
            notice: None,
        }),
        Some(first) => first.fields.insert(0, toggle),
    }
    sections
}

/// Raw text of a string or number (`GetString` / `GetRawText`).
pub(super) fn scalar(n: &Node<'_>) -> Option<String> {
    match &n.value {
        Value::String(s) => Some(s.clone()),
        Value::Number(raw) => Some((*raw).to_owned()),
        _ => None,
    }
}

impl Reader<'_> {
    pub(super) fn section(&mut self, s: &Node<'_>, id: &str, keys: &mut CiSet) -> Option<Section> {
        if !s.is_object() {
            self.skip(format!("a section ({}) isn't an object, so it was left out.", s.short()));
            return None;
        }
        let title = s.get("title").and_then(Node::as_str).map(|raw| trim(&displayable(raw, false)).to_owned());
        let Some(title) = title.filter(|t| !t.is_empty()) else {
            self.skip("a section has no title, so it was left out.".to_owned());
            return None;
        };
        let rule = self.rule(s, &format!("section {title}'s visibleWhen"), "the section always shows");
        self.repeats(s, &format!("section {title}"));
        self.unknown(s, &["title", "visibleWhen", "fields", "records", "collapsedUnlessSet", "notice"], |m| {
            format!("section {title}: Apex doesn't know the member '{m}', so it was ignored.")
        });
        let collapsed = self.boolean(s, "collapsedUnlessSet", &format!("section {title}"));
        let notice = self.line(s, "notice", &format!("section {title}'s notice"));

        let mut fields = Vec::new();
        if let Some(f) = s.get("fields") {
            match f.as_array() {
                None => self.skip(format!("section {title}'s fields isn't a list, so it has none.")),
                Some(items) => {
                    for item in items {
                        if let Some(field) = self.field(item, id, &title, keys) {
                            fields.push(field);
                        }
                    }
                }
            }
        }
        let mut records = Vec::new();
        if let Some(r) = s.get("records") {
            match r.as_array() {
                None => self.skip(format!("section {title}'s records isn't a list, so it has none.")),
                Some(items) => {
                    for item in items {
                        if let Some(list) = self.record_list(item, id, &title) {
                            records.push(list);
                        }
                    }
                }
            }
        }
        for list in &records {
            if let Some(after) = &list.after
                && !fields.iter().any(|f: &Field| eq_ignore_case(&f.def.key, after))
            {
                let message = format!(
                    "{}'s after names {after}, which isn't a field of section {title}, so the table goes after its \
                     fields.",
                    list.def.key
                );
                self.note(message);
            }
        }
        Some(Section { title, rule, fields, records, collapsed_unless_set: collapsed, notice })
    }

    fn field(&mut self, f: &Node<'_>, id: &str, section: &str, keys: &mut CiSet) -> Option<Field> {
        if !f.is_object() {
            self.skip(format!("a field in {section} ({}) isn't an object, so it was left out.", f.short()));
            return None;
        }
        let Some(key) = f.get("key").and_then(Node::as_str).filter(|k| is_key(k)).map(str::to_owned) else {
            self.skip(format!(
                "a field in {section} has no key, or one that isn't a GDT key name, so it was left out."
            ));
            return None;
        };
        if !keys.add(&key) {
            self.skip(format!("{key} is declared twice; the second one was left out."));
            return None;
        }
        if let Some(owner) = self.owner_list(&key) {
            keys.remove(&key);
            self.skip(format!("{key} is one of {owner}'s numbered keys, so its field was left out."));
            return None;
        }
        let Some(kind) = f.get("kind").and_then(Node::as_str).filter(|k| KINDS.contains(k)).map(str::to_owned) else {
            keys.remove(&key);
            self.skip(format!("{key}'s kind isn't one of {}, so it was left out.", KINDS.join(", ")));
            return None;
        };
        self.repeats(f, &key);
        const KNOWN: &[&str] = &[
            "key",
            "kind",
            "label",
            "description",
            "default",
            "min",
            "max",
            "step",
            "integer",
            "choices",
            "refType",
            "visibleWhen",
            "parts",
        ];
        self.unknown(f, KNOWN, |m| format!("{key}: Apex doesn't know the member '{m}', so it was ignored."));

        let mut parts = None;
        if let Some(p) = f.get_set("parts") {
            if kind == "text" {
                parts = self.parts(p, id, section, &key);
            } else {
                self.note(format!("{key}: parts apply to text fields only, so they were ignored."));
            }
        }
        let property_kind = match kind.as_str() {
            "number" => PropertyKind::Number,
            "toggle" => PropertyKind::Toggle,
            "choice" => PropertyKind::Choice,
            "assetRef" | "anim" => PropertyKind::AssetRef,
            _ => PropertyKind::Text,
        };
        let label = self.label(f, &key).unwrap_or_else(|| key.clone());
        let description = self.description(f, &key).unwrap_or_default();
        let mut d = def(&key, &label, section, property_kind, &description, id);
        let value = self.default(f, &key, &kind);
        if let Some(v) = &value {
            d.default = v.clone();
        }
        match kind.as_str() {
            "number" => d = self.number(f, &key, d),
            "toggle" if d.default != "0" && d.default != "1" => {
                if let Some(v) = &value {
                    self.note(format!("{key}'s default ({v}) isn't 0 or 1, so it is 0."));
                }
                d.default = "0".to_owned();
            }
            "choice" => d = self.choices(f, &key, d),
            "assetRef" => match self.string(f, "refType", &key).filter(|r| !r.is_empty()) {
                Some(r) => d.ref_type = r,
                None => {
                    keys.remove(&key);
                    self.skip(format!(
                        "{key} is an assetRef with no refType (the asset type it names), so it was left out."
                    ));
                    return None;
                }
            },
            "anim" => d.ref_type = "xanim".to_owned(),
            _ => {}
        }
        self.misplaced(f, &key, &kind);
        for stem in unnumbered(&key) {
            self.keys_numbered.add(stem);
        }
        let rule = self.rule(f, &format!("{key}'s visibleWhen"), "it always shows");
        Some(Field { def: d, rule, parts })
    }

    /// Members of a field that apply to another kind: noted and ignored.
    fn misplaced(&mut self, f: &Node<'_>, key: &str, kind: &str) {
        if kind != "number" {
            for numeric in ["min", "max", "step", "integer"] {
                if f.get(numeric).is_some() {
                    self.note(format!("{key}: {numeric} applies to number fields only, so it was ignored."));
                }
            }
        }
        if kind != "choice" && f.get("choices").is_some() {
            self.note(format!("{key}: choices apply to choice fields only, so they were ignored."));
        }
        if kind != "assetRef" && f.get("refType").is_some() {
            self.note(format!("{key}: refType applies to assetRef fields only, so it was ignored."));
        }
    }

    /// A text field's `parts`. One bad part leaves out all of them (the field stays one text box): a part missing from
    /// the middle would put every later value under the wrong name.
    fn parts(&mut self, e: &Node<'_>, id: &str, section: &str, key: &str) -> Option<Vec<PropertyDef>> {
        let Some(items) = e.as_array().filter(|a| !a.is_empty()) else {
            self.skip(format!("{key}'s parts isn't a list of parts, so it is edited as one value."));
            return None;
        };
        let mut parts: Vec<PropertyDef> = Vec::new();
        for p in items {
            let place = format!("{key} part {}", parts.len() + 1);
            let name = p.is_object().then(|| p.get("name").and_then(Node::as_str)).flatten();
            let Some(name) =
                name.filter(|n| is_key(n) && !parts.iter().any(|x| eq_ignore_case(&x.key, n))).map(str::to_owned)
            else {
                self.skip(format!(
                    "{place} has no name, one that isn't a plain name, or one another part has, so {key} is edited \
                     as one value."
                ));
                return None;
            };
            let place = format!("{key}.{name}");
            let Some(kind) = p.get("kind").and_then(Node::as_str).filter(|k| PART_KINDS.contains(k)).map(str::to_owned)
            else {
                self.skip(format!(
                    "{place}'s kind isn't one of {}, so {key} is edited as one value.",
                    PART_KINDS.join(", ")
                ));
                return None;
            };
            self.repeats(p, &place);
            const KNOWN: &[&str] =
                &["name", "kind", "label", "description", "default", "min", "max", "step", "integer", "choices"];
            self.unknown(p, KNOWN, |m| format!("{place}: Apex doesn't know the member '{m}', so it was ignored."));
            let property_kind = match kind.as_str() {
                "number" => PropertyKind::Number,
                "toggle" => PropertyKind::Toggle,
                "choice" => PropertyKind::Choice,
                _ => PropertyKind::Text,
            };
            let label = self.label(p, &place).unwrap_or_else(|| name.clone());
            let description = self.description(p, &place).unwrap_or_default();
            let mut d = def(&name, &label, section, property_kind, &description, id);
            if let Some(value) = self.default(p, &place, &kind) {
                if value.contains(',') {
                    self.note(format!("{place}'s default holds a comma, which would split the value, so it has none."));
                } else {
                    d.default = value;
                }
            }
            match kind.as_str() {
                "number" => d = self.number(p, &place, d),
                "toggle" if !d.default.is_empty() && d.default != "0" && d.default != "1" => {
                    self.note(format!("{place}'s default ({}) isn't 0 or 1, so it has none.", d.default));
                    d.default.clear();
                }
                "choice" => d = self.choices(p, &place, d),
                _ => {}
            }
            parts.push(d);
        }
        Some(parts)
    }

    fn double(&mut self, e: &Node<'_>, name: &str, key: &str) -> Option<f64> {
        let v = e.get_set(name)?;
        match v.as_f64().filter(|d| d.is_finite()) {
            Some(d) => Some(d),
            None => {
                self.note(format!("{key}'s {name} isn't a number, so it was ignored."));
                None
            }
        }
    }

    pub(super) fn number(&mut self, f: &Node<'_>, key: &str, mut d: PropertyDef) -> PropertyDef {
        let min = self.double(f, "min", key);
        let max = self.double(f, "max", key);
        let mut step = self.double(f, "step", key);
        let integer = f.get("integer").and_then(Node::as_bool) == Some(true);
        if f.get("integer").is_some_and(|i| i.as_bool().is_none()) {
            self.note(format!("{key}: integer isn't true or false, so it was ignored."));
        }
        match (min, max) {
            (Some(lo), Some(hi)) => {
                if hi > lo {
                    d.min = lo;
                    d.max = hi;
                } else {
                    self.note(format!("{key}'s max isn't above its min, so it has no range."));
                }
            }
            (None, None) => {}
            _ => self.note(format!("{key} has only one of min and max; a range needs both, so it has none.")),
        }
        if step.is_some_and(|s| s <= 0.0) {
            self.note(format!("{key}'s step isn't above 0, so it was ignored."));
            step = None;
        }
        // As the deffile importer steps a float without one: a hundredth of the range's order of magnitude.
        let fallback = if integer {
            1.0
        } else if d.has_range() {
            10f64.powf((d.max - d.min).log10().floor() - 2.0).clamp(0.001, 1.0)
        } else {
            0.1
        };
        d.step = step.unwrap_or(fallback);
        d.is_integer = integer;
        if !d.default.is_empty() && crate::rule::number(&d.default).is_none() {
            self.note(format!("{key}'s default ({}) isn't a number.", d.default));
        }
        d
    }

    /// A choice's `choices`: values as written (strings or numbers), or `{ "value": v, "label": text }` objects whose
    /// label the dropdown shows. A list with any label labels every value (a plain one is its own label).
    pub(super) fn choices(&mut self, f: &Node<'_>, key: &str, mut d: PropertyDef) -> PropertyDef {
        let Some(items) = f.get("choices").and_then(Node::as_array) else {
            self.note(format!("{key} is a choice with no choices list, so any value is accepted."));
            d.choices = Vec::new();
            return d;
        };
        let mut values: Vec<String> = Vec::new();
        let mut labels = Vec::new();
        let mut labelled = false;
        for item in items {
            let mut label = None;
            let mut value = scalar(item);
            if value.is_none()
                && item.is_object()
                && let Some(v) = item.get("value").and_then(scalar)
            {
                value = Some(v);
                label = self.label(item, key);
                labelled = true;
                self.unknown(item, &["value", "label"], |m| {
                    format!("{key}: Apex doesn't know the choice member '{m}', so it was ignored.")
                });
            }
            let Some(value) = value else {
                self.note(format!(
                    "{key}: a choice ({}) isn't a string, a number or a {{ value, label }}, so it was ignored.",
                    item.short()
                ));
                continue;
            };
            if values.iter().any(|v| eq_ignore_case(v, &value)) {
                self.note(format!("{key} lists the choice {value} twice; the first is used."));
                continue;
            }
            labels.push(label.unwrap_or_else(|| value.clone()));
            values.push(value);
        }
        d.choices = values;
        d.choice_labels = labelled.then_some(labels);
        d
    }

    /// The default as the GDT would hold it: numbers keep the manifest's spelling, true/false are 1/0 (toggles only).
    pub(super) fn default(&mut self, f: &Node<'_>, key: &str, kind: &str) -> Option<String> {
        let d = f.get_set("default")?;
        match &d.value {
            Value::String(s) => Some(s.clone()),
            Value::Number(raw) => {
                if d.as_f64().is_some_and(f64::is_finite) {
                    Some((*raw).to_owned())
                } else {
                    self.note(format!(
                        "{key}'s default ({}) is too large to be a number, so it was ignored.",
                        d.short()
                    ));
                    None
                }
            }
            Value::Bool(b) if kind == "toggle" => Some(if *b { "1" } else { "0" }.to_owned()),
            _ => {
                self.note(format!("{key}'s default ({}) isn't a value Apex can write, so it was ignored.", d.short()));
                None
            }
        }
    }
}
