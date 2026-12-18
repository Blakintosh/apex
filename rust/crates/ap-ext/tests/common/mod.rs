//! Shared by the integration tests: the fixtures folder, and the dumps the C# oracle (`oracle/Program.cs`) writes, made
//! here from the port in the same format, so a run compares line for line.

#![allow(dead_code, reason = "each test crate uses part of this module")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test helpers")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ap_ext::loader::{self, Loaded};
use ap_ext::manifest::{DisplayColumn, Item, Manifest, RecordList};
use ap_ext::records::{self, RecordFields};
use ap_ext::registry::Registry;
use ap_ext::rule::{Rule, truthy};
use ap_ext::{export, key_text, parts};
use ap_gdf::ci::CiMap;
use ap_gdf::num::format_r;
use ap_gdf::{AssetSchema, PropertyDef, PropertyKind};
use ap_model::record::Values;

mod sim;
#[allow(unused_imports, reason = "each test crate uses part of this module")]
pub use sim::*;

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures")
}

pub fn golden(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("golden {name}: {e}"))
}

pub fn group(name: &str) -> PathBuf {
    fixtures().join("manifests").join(name)
}

/// The Apex.Shots weapon-tech fixture manifest, loaded.
pub fn weapon_tech() -> Manifest {
    let mut loaded = loader::load_all(&group("main"));
    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
    loaded.manifests.remove(0)
}

pub fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r")
}

pub fn esc_opt(s: Option<&str>) -> String {
    s.map_or_else(|| "\u{2400}".to_owned(), esc)
}

pub fn unesc(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&n) = chars.peek()
            && matches!(n, '\\' | 'n' | 'r' | 't')
        {
            chars.next();
            out.push(match n {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                _ => '\\',
            });
        } else {
            out.push(c);
        }
    }
    out
}

fn b(v: bool) -> &'static str {
    if v { "1" } else { "0" }
}

fn f(v: f32) -> String {
    format!("{:08x}", v.to_bits())
}

fn kind(k: PropertyKind) -> &'static str {
    match k {
        PropertyKind::Text => "Text",
        PropertyKind::Number => "Number",
        PropertyKind::Toggle => "Toggle",
        PropertyKind::Choice => "Choice",
        PropertyKind::AssetRef => "AssetRef",
    }
}

pub fn def(p: &PropertyDef) -> String {
    let fields: Vec<String> = vec![
        esc(&p.key),
        esc(&p.label),
        esc(&p.category),
        kind(p.kind).into(),
        esc(&p.description),
        esc(&p.default),
        format_r(p.min),
        format_r(p.max),
        format_r(p.step),
        b(p.is_integer).into(),
        esc(&p.choices.join("\u{1f}")),
        esc_opt(p.choice_labels.as_ref().map(|l| l.join("\u{1f}")).as_deref()),
        esc(&p.ref_type),
        esc(&p.extension),
    ];
    fields.join("\u{1e}")
}

fn line(fields: &[String]) -> String {
    let mut s = fields.join("\t");
    s.push('\n');
    s
}

// ── Manifests ───────────────────────────────────────────────────────────

pub fn dump_group(out: &mut String, name: &str, loaded: &Loaded) {
    out.push_str(&format!("#group\t{name}\n"));
    for d in &loaded.diagnostics {
        out.push_str(&format!("!\t{:?}\t{}\t{}\n", d.problem, esc(&d.extension), esc(&d.message)));
    }
    for m in &loaded.manifests {
        dump_manifest(out, m);
    }
}

pub fn dump_manifest(out: &mut String, m: &Manifest) {
    out.push_str(&line(&[
        "M".into(),
        esc(&m.id),
        esc(&m.version),
        esc(&m.title),
        esc_opt(m.off_notice.as_deref()),
        esc_opt(m.notice.as_deref()),
        esc(&m.targets.join("\u{1f}")),
        esc_opt(m.enabled_by.as_deref()),
        esc_opt(m.export.as_ref().map(|x| format!("{}\u{1f}{}\u{1f}{}", x.format, x.header, x.command)).as_deref()),
        esc_opt(m.consumer.as_ref().map(|c| format!("{}\u{1f}{}", c.file, c.contains)).as_deref()),
        esc_opt(m.simulator.as_ref().map(|s| s.module.as_str())),
    ]));
    for n in &m.notes {
        out.push_str(&format!("N\t{}\n", esc(n)));
    }
    for s in &m.sections {
        out.push_str(&format!(
            "S\t{}\t{}\t{}\t{}\n",
            esc(&s.title),
            esc_opt(s.rule.as_ref().map(Rule::text)),
            b(s.collapsed_unless_set),
            esc_opt(s.notice.as_deref())
        ));
        for fld in &s.fields {
            let count = fld.parts.as_ref().map_or(-1, |p| p.len() as i64);
            out.push_str(&format!("F\t{}\t{}\t{count}\n", def(&fld.def), esc_opt(fld.rule.as_ref().map(Rule::text))));
            for p in fld.parts.iter().flatten() {
                out.push_str(&format!("P\t{}\n", def(p)));
            }
        }
        for l in &s.records {
            let display: Vec<String> = l
                .display_columns()
                .iter()
                .map(|c| match c {
                    DisplayColumn::Column(i) => format!("c{i}"),
                    DisplayColumn::Combine(g) => format!("g{g}"),
                })
                .collect();
            let unique: Vec<&str> = l.unique.iter().map(|&i| l.columns[i].name.as_str()).collect();
            out.push_str(&format!(
                "L\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                def(&l.def),
                esc(&l.base),
                l.max_rows.map_or_else(|| "\u{2400}".to_owned(), |m| m.to_string()),
                esc_opt(l.rule.as_ref().map(Rule::text)),
                esc_opt(l.after.as_deref()),
                esc(&unique.join("\u{1f}")),
                display.join(",")
            ));
            for c in &l.columns {
                out.push_str(&format!(
                    "C\t{}\t{}\t{}\t{}\t{}\t{}\n",
                    esc(&c.name),
                    esc(&c.prefix),
                    b(c.named),
                    b(c.optional),
                    b(c.hidden),
                    def(&c.def)
                ));
            }
            for k in &l.checks {
                out.push_str(&format!("K\t{}\t{}\n", esc(k.rule.text()), esc(&k.message)));
            }
            for g in &l.combines {
                let cols: Vec<String> = g.columns.iter().map(usize::to_string).collect();
                out.push_str(&format!("G\t{}\t{}\t{}\n", esc(&g.name), cols.join(","), def(&g.def)));
            }
        }
        let items: Vec<&str> = s.items().iter().map(Item::key).collect();
        out.push_str(&format!("I\t{}\n", esc(&items.join("\u{1f}"))));
    }
}

/// Every manifest group, loaded, by name.
pub fn groups() -> BTreeMap<String, Loaded> {
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(fixtures().join("manifests")).unwrap() {
        let p = e.unwrap().path();
        out.insert(p.file_name().unwrap().to_string_lossy().into_owned(), loader::load_all(&p));
    }
    out
}

pub fn manifests_dump(groups: &BTreeMap<String, Loaded>) -> String {
    let mut out = String::new();
    for (name, loaded) in groups {
        dump_group(&mut out, name, loaded);
    }
    out
}

pub fn lines_of(name: &str) -> Vec<String> {
    std::fs::read_to_string(fixtures().join(name))
        .unwrap()
        .split('\n')
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

// ── Rules ───────────────────────────────────────────────────────────────

pub fn rule_values(k: &str) -> Option<String> {
    let v = match k.to_ascii_lowercase().as_str() {
        "on1" => "1",
        "off0" => "0",
        "empty" => "",
        "word" => "on",
        "no" => "off",
        "n5" => "5",
        "n05" => "0.5",
        "neg" => "-2",
        "text" => "abc",
        "path" => r"a\b\c",
        "upper" => "HOLD",
        "nan" => "NaN",
        "inf" => "Infinity",
        "spaced" => " 2 ",
        "wta" => "x",
        _ => return None,
    };
    Some(v.to_owned())
}

pub fn rules_dump() -> String {
    let mut out = String::new();
    for raw in lines_of("rules.txt") {
        let rule = unesc(&raw);
        match Rule::parse(&rule) {
            Err(e) => out.push_str(&format!("R\t{}\terr\t{}\n", esc(&rule), esc(&e))),
            Ok(r) => {
                let keys: Vec<&str> = r.keys().collect();
                out.push_str(&format!(
                    "R\t{}\tok\t{}\t{}\n",
                    esc(&rule),
                    b(r.evaluate(&rule_values)),
                    esc(&keys.join("\u{1f}"))
                ));
            }
        }
    }
    for v in [
        "",
        " ",
        "0",
        "0.0",
        "-0",
        "1",
        "on",
        "OFF",
        "No",
        "false",
        "FALSE ",
        "x",
        "NaN",
        "Infinity",
        "1e5",
        " 0 ",
        "0x1",
        "\u{a0}0\u{a0}",
    ] {
        out.push_str(&format!("T\t{}\t{}\n", esc(v), b(truthy(v))));
    }
    out
}

// ── Codecs ──────────────────────────────────────────────────────────────

pub fn exists(_: &str, name: &str) -> bool {
    name != "vm_missing"
}

/// The manifests the codec dumps read their lists and fields from.
pub fn codec_manifests(groups: &BTreeMap<String, Loaded>) -> Vec<Manifest> {
    ["main", "grammar", "pass", "records"].iter().flat_map(|g| groups[*g].manifests.iter().cloned()).collect()
}

pub fn list<'m>(manifests: &'m [Manifest], key: &str) -> &'m RecordList {
    manifests.iter().flat_map(Manifest::records).find(|l| l.def.key == key).unwrap()
}

pub fn records_dump(manifests: &[Manifest]) -> String {
    let mut out = String::new();
    let mut by_list: BTreeMap<String, Vec<RecordFields>> = BTreeMap::new();
    for raw in lines_of("records.txt") {
        let (key, rec) = raw.split_once('\t').unwrap();
        let l = list(manifests, key);
        let record = unesc(rec);
        let fields = records::parse(l, &record);
        out.push_str(&format!("r\t{}\t{}\n", l.def.key, esc(&record)));
        let missing: String = fields.missing_prefix.iter().map(|&m| b(m)).collect();
        out.push_str(&format!(
            "cells\t{}\textras\t{}\tmissing\t{missing}\n",
            esc(&fields.cells.join("\u{1f}")),
            esc(&fields.extras.join("\u{1f}"))
        ));
        out.push_str(&format!(
            "format\t{}\t{}\n",
            esc(&records::format(l, &fields.cells, &fields.extras)),
            esc(&records::format(l, &fields.cells, &[]))
        ));
        out.push_str(&format!(
            "fill\t{}\t{}\n",
            esc(&records::fill_hidden(l, &record, true)),
            esc(&records::fill_hidden(l, &record, false))
        ));
        for p in records::problems(l, &fields, &exists) {
            out.push_str(&format!("problem\t{}\n", esc(&p)));
        }
        let display: Vec<String> = l.display_columns().iter().map(|&c| records::display_cell(l, &fields, c)).collect();
        out.push_str(&format!("display\t{}\n", esc(&display.join("\u{1f}"))));
        for c in &l.columns {
            out.push_str(&format!(
                "value\t{}\t{}\n",
                c.name,
                esc_opt(records::value_of(l, &fields, &c.name).as_deref())
            ));
        }
        by_list.entry(l.def.key.clone()).or_default().push(fields);
    }
    for (key, rows) in &by_list {
        let l = list(manifests, key);
        let repeats: Vec<String> =
            records::repeats(l, rows).iter().map(|r| r.map_or(-1, |i| i as i64).to_string()).collect();
        out.push_str(&format!("repeats\t{key}\t{}\t{}\n", repeats.join(","), esc(&records::unique_labels(l))));
    }
    for raw in lines_of("paste.txt") {
        let (key, text) = raw.split_once('\t').unwrap();
        let l = list(manifests, key);
        out.push_str(&format!("paste\t{}\t{}\n", l.def.key, esc(&records::parse_rows(l, &unesc(text)).join("\u{1f}"))));
    }
    let values: Values = [
        ("wtKick10", "j"),
        ("wtKick2", "b"),
        ("wtKickPct", "x"),
        ("wtKick", "y"),
        ("WTKICK1", "a"),
        ("wtKick01", "a0"),
        ("wtKick3a", "z"),
        ("wtKick001", "a00"),
        ("wtKick999999999", "big"),
        ("wtKick1000000000", "over"),
        ("wtKıck4", "dotless"),
    ]
    .into_iter()
    .map(|(k, v)| (k, v.to_owned()))
    .collect();
    let rows: Vec<String> = records::rows(values.iter(), list(manifests, "wtKick#"))
        .iter()
        .map(|r| format!("{}={}={}", r.number, r.key, r.value))
        .collect();
    out.push_str(&format!("rows\t{}\n", esc(&rows.join("\u{1f}"))));
    out
}

fn field_parts<'m>(manifests: &'m [Manifest], key: &str) -> &'m [PropertyDef] {
    manifests.iter().flat_map(Manifest::fields).find(|f| f.def.key == key).and_then(|f| f.parts.as_deref()).unwrap()
}

pub fn parts_dump(manifests: &[Manifest]) -> String {
    let mut out = String::new();
    for raw in lines_of("parts.txt") {
        let f: Vec<String> = raw.split('\t').map(unesc).collect();
        let p = field_parts(manifests, &f[1]);
        match f[0].as_str() {
            "S" => out.push_str(&format!(
                "S\t{}\t{}\t{}\t{}\n",
                esc(&f[2]),
                f[3],
                esc(&f[4]),
                esc(&parts::set(&f[2], f[3].parse().unwrap(), &f[4], p))
            )),
            "Q" => {
                let problems: Vec<String> = parts::problems(p, &f[2], &exists)
                    .into_iter()
                    .map(|(i, m)| format!("{}:{m}", i.map_or(-1, |i| i as i64)))
                    .collect();
                out.push_str(&format!("Q\t{}\t{}\n", esc(&f[2]), esc(&problems.join("\u{1f}"))));
            }
            "C" => out.push_str(&format!(
                "C\t{}\t{}\t{}\n",
                esc(&f[2]),
                esc(&f[3]),
                esc_opt(parts::changed(p, &f[2], &f[3]).as_deref())
            )),
            _ => {}
        }
    }
    out
}

pub fn notes_dump(notes: &Manifest, weapon_tech: &Manifest) -> String {
    let mut out = String::new();
    let text = std::fs::read_to_string(fixtures().join("notes.txt")).unwrap();
    for l in text.split('\n') {
        let note = unesc(l);
        out.push_str(&format!(
            "N\t{}\t{}\t{}\n",
            esc(&note),
            esc(&key_text::to_labels(&note, notes)),
            esc(&key_text::to_labels(&note, weapon_tech))
        ));
    }
    out
}

pub fn export_dump(manifests: &[Manifest]) -> String {
    let mut out = String::new();
    let mut current: Option<(Manifest, String, Values, Values)> = None;
    let flush = |out: &mut String, c: &Option<(Manifest, String, Values, Values)>| {
        let Some((m, asset, own, inherited)) = c else { return };
        let text = export::write(
            m.export.as_ref().unwrap(),
            asset,
            &m.sections,
            m.enabled_by.as_deref(),
            &|k| own.get(k).or_else(|| inherited.get(k)).cloned(),
            &|l| ap_ext::asset::own_rows(own, l).or_else(|| inherited.get(&l.def.key).cloned()),
        );
        out.push_str(&format!("E\t{}\t{asset}\t{}\n", m.id, esc(&text)));
    };
    for raw in lines_of("export.txt") {
        let f: Vec<String> = raw.split('\t').map(unesc).collect();
        if let Some(id) = f[0].strip_prefix('@') {
            flush(&mut out, &current);
            let m = manifests.iter().find(|m| m.id == id).unwrap().clone();
            current = Some((m, f[1].clone(), Values::new(), Values::new()));
        } else if let Some((_, _, own, inherited)) = current.as_mut() {
            let target = if f[0] == "V" { own } else { inherited };
            target.insert(f[1].as_str(), f[2].clone());
        }
    }
    flush(&mut out, &current);
    out
}

pub fn schema(type_name: &str, keys: &[&str]) -> Arc<AssetSchema> {
    Arc::new(AssetSchema::new(
        type_name,
        &format!("{type_name}.gdf"),
        keys.iter().map(|k| PropertyDef::new(k, k, "General", PropertyKind::Text, "")).collect(),
    ))
}

pub fn registry_dump() -> String {
    let mut out = String::new();
    let schemas: CiMap<Arc<AssetSchema>> = [
        ("weapon", schema("weapon", &["damage", "clipSize", "displayName"])),
        ("bulletweapon", schema("bulletweapon", &["damage", "wtKick5"])),
        ("testweapon", schema("testweapon", &["tsSlot1"])),
        ("xmodel", schema("xmodel", &["filename"])),
    ]
    .into_iter()
    .fold(CiMap::new(), |mut m, (k, v)| {
        m.insert(k, v);
        m
    });
    let registry = Registry::load(&group("clash"));
    for t in ["weapon", "bulletweapon", "testweapon", "xmodel", "weapon", "nothing"] {
        let merged = schemas.get(t).map(|s| registry.for_type(s)).unwrap_or_default();
        out.push_str(&format!("T\t{t}\t{}\n", merged.len()));
        for s in merged.iter() {
            for section in &s.sections {
                let fields: Vec<&str> = section.fields.iter().map(|f| f.def.key.as_str()).collect();
                let lists: Vec<&str> = section.records.iter().map(|r| r.def.key.as_str()).collect();
                out.push_str(&format!(
                    "X\t{}\t{}\t{}\t{}\n",
                    s.id(),
                    esc(&section.title),
                    esc(&fields.join("\u{1f}")),
                    esc(&lists.join("\u{1f}"))
                ));
            }
        }
    }
    for d in registry.diagnostics() {
        out.push_str(&format!("!\t{:?}\t{}\t{}\n", d.problem, esc(&d.extension), esc(&d.message)));
    }
    out
}

/// The lines of `got` and `want` that differ, as a short report (first 40).
pub fn diff(want: &str, got: &str) -> Vec<String> {
    let (w, g): (Vec<&str>, Vec<&str>) = (want.lines().collect(), got.lines().collect());
    let mut out = Vec::new();
    for i in 0..w.len().max(g.len()) {
        let (a, b) = (w.get(i).copied().unwrap_or("<none>"), g.get(i).copied().unwrap_or("<none>"));
        if a != b {
            out.push(format!("line {}:\n  want {a}\n  got  {b}", i + 1));
            if out.len() >= 40 {
                break;
            }
        }
    }
    out
}
