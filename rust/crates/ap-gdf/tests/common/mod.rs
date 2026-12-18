//! Shared by the integration tests: a [`Source`] over a real folder (read only), and the schema dump the C# oracle
//! writes in the same format, so a run can be compared line for line.

#![allow(dead_code, reason = "each test crate uses part of this module")]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use ap_gdf::buttons::{ButtonRequest, ButtonServices, ValueOf};
use ap_gdf::num::format_r;
use ap_gdf::{AssetSchema, CiMap, GdfRuntime, Loaded, PropertyKind, Source};

/// A deffiles folder on disk. Only ever reads.
pub struct DirSource {
    pub root: PathBuf,
}

impl Source for DirSource {
    #[allow(clippy::disallowed_methods, reason = "the test source reads its fixture or install folder, read only")]
    fn read(&self, relative: &str) -> Option<Vec<u8>> {
        std::fs::read(self.root.join(relative)).ok()
    }

    #[allow(clippy::disallowed_methods, reason = "the test source lists its fixture or install folder")]
    fn files(&self) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(&self.root) else { return Vec::new() };
        rd.flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| e.file_name().into_string().ok())
            .collect()
    }
}

pub fn fixtures() -> DirSource {
    DirSource { root: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures") }
}

fn esc(s: Option<&str>) -> String {
    match s {
        None => "\u{2400}".to_owned(),
        Some(s) => s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r"),
    }
}

/// One line per property, the C# oracle's format (`GdfOracle`, Program.cs).
pub fn dump_schema(s: &AssetSchema, entries: usize, out: &mut String) {
    out.push_str(&format!("#{}\t{}\t{}\t{}\n", s.type_name, entries, s.properties.len(), s.gdf_name));
    for p in &s.properties {
        let b = |v: bool| if v { "1".to_owned() } else { "0".to_owned() };
        let fields: Vec<Option<String>> = vec![
            Some(p.key.clone()),
            Some(p.label.clone()),
            Some(p.category.clone()),
            Some(p.subgroup.clone()),
            Some(format!("{:?}", p.kind)),
            Some(p.default.clone()),
            Some(format_r(p.min)),
            Some(format_r(p.max)),
            Some(format_r(p.step)),
            Some(b(p.is_integer)),
            Some(p.choices.join("\u{1f}")),
            p.choice_labels.as_ref().map(|l| l.join("\u{1f}")),
            Some(p.ref_type.clone()),
            p.vector_key.clone(),
            p.vector_title.clone(),
            p.vector_part.clone(),
            Some(format!("{:?}", p.file_kind)),
            Some(p.relative_root.clone()),
            Some(b(p.default_visible)),
            Some(format!("{:?}", p.text_editor)),
            Some(p.file_filter.clone()),
            Some(b(p.show_alpha)),
            Some(p.model_keys.join("\u{1f}")),
            Some(p.description.clone()),
        ];
        let line: Vec<String> = fields.iter().map(|f| esc(f.as_deref())).collect();
        out.push_str(&line.join("\t"));
        out.push('\n');
    }
}

/// Every loaded schema in name order, then the warnings (sorted), as the oracle writes them.
pub fn dump(loaded: &Loaded, warnings: &[String]) -> String {
    let mut names: Vec<&str> = loaded.schemas.keys().collect();
    names.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(a, b));
    let mut out = String::new();
    for n in names {
        let (Some(s), Some(t)) = (loaded.schemas.get(n), loaded.types.get(n)) else { continue };
        dump_schema(s, t.entries, &mut out);
    }
    let mut w: Vec<&String> = warnings.iter().collect();
    w.sort();
    for w in w {
        out.push('!');
        out.push_str(&esc(Some(w)));
        out.push('\n');
    }
    out
}

fn join<S: AsRef<str>>(xs: Option<&[S]>) -> String {
    match xs {
        None => "\u{2400}".to_owned(),
        Some(xs) => xs.iter().map(AsRef::as_ref).collect::<Vec<_>>().join("\u{1f}"),
    }
}

fn opt(d: Option<f64>) -> String {
    d.map_or_else(|| "\u{2400}".to_owned(), format_r)
}

fn sorted<'a>(keys: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut v: Vec<&str> = keys.collect();
    v.sort_unstable();
    v
}

/// One overlay in the oracle's format.
pub fn dump_overlay(
    out: &mut String,
    type_name: &str,
    seed: &str,
    overlay: Option<&ap_gdf::SchemaOverlay>,
    arranged: Option<&AssetSchema>,
) {
    out.push_str(&format!("@{type_name}\t{seed}\t{}\n", if overlay.is_some() { "ok" } else { "null" }));
    let Some(o) = overlay else { return };
    let e = |s: &str| esc(Some(s));
    let eo = |s: &Option<String>| esc(s.as_deref());
    for k in sorted(o.rules.keys()) {
        let Some(r) = o.rules.get(k) else { continue };
        out.push_str(&format!(
            "r\t{}\t{}\t{}\t{}\t{}\n",
            e(k),
            u8::from(r.visible),
            u8::from(r.enabled),
            e(&join(r.choices.as_deref())),
            e(&join(r.choice_labels.as_deref()))
        ));
    }
    out.push_str(&format!("q\t{}\n", e(&sorted(o.queried_keys.keys()).join("\u{1f}"))));
    if let Some(layout) = &o.layout {
        for k in sorted(layout.keys()) {
            let Some(l) = layout.get(k) else { continue };
            out.push_str(&format!(
                "l\t{}\t{}\t{}\t{}\t{}\t{}",
                e(k),
                e(&l.category),
                eo(&l.title),
                l.order,
                u8::from(l.placed),
                e(&l.subgroup)
            ));
            if let Some(c) = &l.component {
                out.push_str(&format!(
                    "\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    eo(&c.vector_key),
                    eo(&c.vector_title),
                    eo(&c.vector_part),
                    eo(&c.default),
                    opt(c.min),
                    opt(c.max),
                    opt(c.step)
                ));
            }
            out.push('\n');
        }
    }
    for g in &o.buttons {
        let buttons: Vec<String> =
            g.buttons.iter().map(|b| format!("{}\u{1e}{}\u{1e}{}", b.label, b.callback, b.param)).collect();
        out.push_str(&format!(
            "b\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            e(&g.name),
            e(&g.title),
            eo(&g.tool_tip),
            e(&g.category),
            eo(&g.anchor_key),
            eo(&g.next_key),
            u8::from(g.visible),
            u8::from(g.enabled),
            e(&buttons.join("\u{1f}"))
        ));
    }
    for k in sorted(o.unsaved_values.keys()) {
        let v = o.unsaved_values.get(k).map_or("", String::as_str);
        out.push_str(&format!("u\t{}\t{}\n", e(k), e(v)));
    }
    out.push_str(&format!("s\t{}\n", e(&sorted(o.saved_off_schema.keys()).join("\u{1f}"))));
    if let Some(a) = arranged {
        let props: Vec<String> =
            a.properties.iter().map(|p| format!("{}\u{1e}{}\u{1e}{}", p.key, p.category, p.label)).collect();
        out.push_str(&format!("a\t{}\n", e(&props.join("\u{1f}"))));
    }
}

/// `\`, tab, CR and LF escaped, as the oracle writes text.
pub fn esc_text(s: &str) -> String {
    esc(Some(s))
}

fn esc_opt(s: Option<&str>) -> String {
    esc(s)
}

fn sorted_names(loaded: &Loaded) -> Vec<&str> {
    let mut names: Vec<&str> = loaded.schemas.keys().collect();
    names.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(a, b));
    names
}

/// Two overlays per type, as the oracle evaluates them: an empty seed, and one flipping every toggle from its
/// default. Returns the dump and how many overlays were not `None`.
pub fn dump_overlays(runtime: &GdfRuntime, loaded: &Loaded) -> (String, usize) {
    let mut out = String::new();
    let mut count = 0;
    for name in sorted_names(loaded) {
        let Some(schema) = loaded.schemas.get(name) else { continue };
        let mut flipped = CiMap::new();
        for p in schema.properties.iter().filter(|p| p.kind == PropertyKind::Toggle) {
            flipped.insert(&p.key, if p.default == "1" { "0" } else { "1" }.to_owned());
        }
        for (seed_name, seed) in [("empty", CiMap::new()), ("flipped", flipped)] {
            let asset = format!("apex_oracle_{name}");
            let overlay = runtime.evaluate_overlay(name, &asset, &Arc::new(seed), schema, false);
            let arranged = overlay.as_ref().map(|o| runtime.arrange(schema, Some(o)));
            dump_overlay(&mut out, name, seed_name, overlay.as_deref(), arranged.as_deref());
            count += usize::from(overlay.is_some());
        }
    }
    (out, count)
}

/// Records what a callback asks; every question is answered YES, as the oracle's services do. The clipboard lasts
/// across runs, like APE's.
#[derive(Default)]
pub struct Services {
    pub messages: RefCell<Vec<String>>,
    clipboard: RefCell<HashMap<String, String>>,
}

impl ButtonServices for Services {
    fn message_box(&self, text: &str, buttons: &str) -> Result<String, String> {
        self.messages.borrow_mut().push(format!("{buttons}:{text}"));
        Ok(if buttons == "YESNO" { "YES" } else { "OK" }.to_owned())
    }
    fn show_xmodel_info(&self, asset_name: &str) {
        self.messages.borrow_mut().push(format!("info:{asset_name}"));
    }
    fn read_text_file(&self, _path: &str) -> Vec<String> {
        Vec::new()
    }
    fn clipboard_get(&self, key: &str) -> String {
        self.clipboard.borrow().get(key).cloned().unwrap_or_default()
    }
    fn clipboard_set(&self, key: &str, value: &str) {
        self.clipboard.borrow_mut().insert(key.to_owned(), value.to_owned());
    }
}

/// Clicks every button of every type's default-state form once on a bare asset (its values the schema defaults),
/// as the oracle does. Each run may poll its clock `polls_allowed` times before it is overdue, standing in for the
/// C#'s five-second limit. Returns the dump and the click count.
pub fn dump_buttons(runtime: &GdfRuntime, loaded: &Loaded, polls_allowed: u64) -> (String, usize) {
    let services = Rc::new(Services::default());
    let mut out = String::new();
    let mut clicks = 0;
    for name in sorted_names(loaded) {
        let Some(schema) = loaded.schemas.get(name) else { continue };
        let asset = format!("apex_oracle_{name}");
        let empty = Arc::new(CiMap::new());
        let Some(overlay) = runtime.evaluate_overlay(name, &asset, &empty, schema, false) else { continue };
        let s = schema.clone();
        let value_of: ValueOf = Rc::new(move |k: &str| s.find(k).map(|p| p.default.clone()).unwrap_or_default());
        for g in &overlay.buttons {
            for b in &g.buttons {
                services.messages.borrow_mut().clear();
                let polls = Cell::new(0u64);
                let overdue = || {
                    polls.set(polls.get() + 1);
                    polls.get() > polls_allowed
                };
                let req = ButtonRequest {
                    asset_name: &asset,
                    values: empty.clone(),
                    value_of: value_of.clone(),
                    inherited_of: value_of.clone(),
                    button: b,
                    services: services.clone(),
                    techsets: None,
                    overdue: Some(&overdue),
                };
                let Some(r) = runtime.run_button(name, req) else { continue };
                clicks += 1;
                let mut pairs: Vec<(&str, &String)> = r.written.iter().collect();
                pairs.sort_unstable_by_key(|(k, _)| *k);
                let written: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}={v}")).collect();
                let cleared = sorted(r.cleared.keys());
                let reads = sorted(r.read.keys());
                let fields = [
                    "B".to_owned(),
                    esc_text(name),
                    esc_text(&g.name),
                    esc_text(&b.label),
                    esc_opt(r.error.as_deref()),
                    esc_text(&written.join("\u{1f}")),
                    esc_text(&cleared.join("\u{1f}")),
                    esc_text(&reads.join("\u{1f}")),
                    esc_opt(r.scroll_to.as_deref()),
                    esc_text(&services.messages.borrow().join("\u{1f}")),
                ];
                out.push_str(&fields.join("\t"));
                out.push('\n');
            }
        }
    }
    (out, clicks)
}

/// The scraped defaults of every `.awi` in `source`, as the oracle writes them. Returns the dump and the file count.
pub fn dump_defaults(source: &DirSource) -> (String, usize) {
    let mut files: Vec<String> =
        source.files().into_iter().filter(|f| f.to_ascii_lowercase().ends_with(".awi")).collect();
    files.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(a, b));
    let mut out = String::new();
    for f in &files {
        let stem = &f[..f.len() - 4];
        out.push_str(&format!("#{stem}\n"));
        let defaults = ap_gdf::defaults::for_type(source, stem);
        let mut keys: Vec<&String> = defaults.keys().collect();
        keys.sort();
        for k in keys {
            out.push_str(&format!("{}\t{}\n", esc_text(k), esc_text(&defaults[k])));
        }
    }
    (out, files.len())
}

/// Compares two dumps line by line, returning the first differences.
pub fn diff(want: &str, got: &str) -> Vec<String> {
    let mut d: Vec<String> = want
        .lines()
        .zip(got.lines())
        .enumerate()
        .filter(|(_, (w, g))| w != g)
        .take(12)
        .map(|(i, (w, g))| format!("line {}\nC#   {w}\nRust {g}", i + 1))
        .collect();
    if d.is_empty() && want.lines().count() != got.lines().count() {
        d.push(format!("C# has {} lines, Rust {}", want.lines().count(), got.lines().count()));
    }
    d
}

/// Everything a load produced, in the order it holds it (the maps' own lookup tables, which print in no fixed
/// order, left out): each schema, then each type's program, placed keys and entry count.
pub fn stable_dump(loaded: &Loaded) -> String {
    let mut out = String::new();
    for (name, schema) in loaded.schemas.iter() {
        out.push_str(&format!("{name}: {schema:?}\n"));
    }
    for (name, t) in loaded.types.iter() {
        // A program's functions sit in a hash map: by name here.
        let mut funcs: Vec<_> = t.program.funcs.iter().collect();
        funcs.sort_by(|a, b| a.0.cmp(b.0));
        out.push_str(&format!("{name}: {} {:?} {funcs:?} {:?}\n", t.entries, t.schema_placed, t.program.globals));
    }
    out
}
