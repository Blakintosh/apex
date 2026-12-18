//! What the helper's answers become: the dependency closure of a stock asset, a clone's result, an undo's, an asset's
//! fields, a preview cache's (C# `StockModels`). Each `parse` reads a `serde_json::Value` the way 0.4.4 read its
//! `JsonElement`: missing or oddly typed fields are empty, but an answer of the wrong *shape* (not an object, or a
//! `deps` without `nodes`) fails the request in words the user can act on (AP-LIB-03).

use std::collections::BTreeMap;

use serde_json::Value;

use crate::error::StockError;
use crate::json::{array, boolean, int, long, object, opt_str, require_object, str, strings, unreadable};
use crate::types;

/// What a clone does with one dependency (the helper's `class`; docs/classify.md). `Carried` only appears in a
/// carry-mode walk: Dragon takes the compiled asset from the stock zone when it links.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StockClass {
    Copy,
    UseShipped,
    Rebuilt,
    Local,
    Embedded,
    Unsupported,
    Missing,
    Carried,
}

impl StockClass {
    /// A class word; anything unknown reads as `Missing`.
    pub fn parse(text: Option<&str>) -> Self {
        match text {
            Some("copy") => Self::Copy,
            Some("use_shipped") => Self::UseShipped,
            Some("rebuilt") => Self::Rebuilt,
            Some("local") => Self::Local,
            Some("embedded") => Self::Embedded,
            Some("carried") => Self::Carried,
            Some("unsupported") => Self::Unsupported,
            _ => Self::Missing,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockNaming {
    pub keep_allowed: bool,
    pub must_rename: bool,
    pub overrides_stock: bool,
    pub why: String,
    pub proposed: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockRef {
    pub id: i32,
    pub how: String,
    pub via: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockRename {
    pub type_: String,
    pub from: String,
    pub to: String,
}

impl StockRename {
    fn parse_all(v: &Value, key: &str) -> Vec<Self> {
        array(v, key).iter().map(|x| Self { type_: str(x, "type"), from: str(x, "from"), to: str(x, "to") }).collect()
    }
}

/// One node of a stock asset's dependency closure, classified against a target map or mod.
#[derive(Debug, Clone, PartialEq)]
pub struct StockDepNode {
    pub id: i32,
    pub type_: String,
    pub name: String,
    pub class: StockClass,
    pub reason: String,
    pub zone: String,
    pub zones: Vec<String>,
    pub naming: Option<StockNaming>,
    pub refs: Vec<StockRef>,
    pub warnings: Vec<String>,
    pub options: Vec<String>,
    /// The node's facts (image size and format, a model's LODs, ...), as the helper sent them; None when it sent none.
    pub facts: Option<Value>,
}

impl StockDepNode {
    pub fn kind(&self) -> String {
        types::kind_of_engine(&self.type_)
    }

    pub fn parse(e: &Value) -> Self {
        Self {
            id: int(e, "id"),
            type_: str(e, "type"),
            name: str(e, "name"),
            class: StockClass::parse(e.get("class").and_then(Value::as_str)),
            reason: str(e, "reason"),
            zone: str(e, "zone"),
            zones: strings(e, "zones"),
            naming: e.get("naming").filter(|n| n.is_object()).map(|n| StockNaming {
                keep_allowed: boolean(n, "keep_allowed"),
                must_rename: boolean(n, "must_rename"),
                overrides_stock: boolean(n, "overrides_stock"),
                why: str(n, "why"),
                proposed: str(n, "proposed"),
            }),
            refs: array(e, "refs").iter().map(|r| StockRef { id: int(r, "id"), how: str(r, "how"), via: opt_str(r, "via") }).collect(),
            warnings: strings(e, "warnings"),
            options: strings(e, "options"),
            facts: e.get("facts").cloned(),
        }
    }
}

/// The answer to `deps`: the closure of a stock asset with what a clone into the target does with each node.
#[derive(Debug, Clone, PartialEq)]
pub struct StockDeps {
    pub root: i32,
    pub resolves_by_name: bool,
    pub prefix: String,
    pub target_name: String,
    pub target_mode: String,
    pub counts: BTreeMap<String, i32>,
    pub renames: Vec<StockRename>,
    pub nodes: Vec<StockDepNode>,
}

impl StockDeps {
    pub fn root_node(&self) -> Option<&StockDepNode> {
        self.nodes.iter().find(|n| n.id == self.root)
    }

    /// How many nodes have each class.
    pub fn count(&self, class: StockClass) -> usize {
        self.nodes.iter().filter(|n| n.class == class).count()
    }

    pub fn parse(e: &Value) -> Result<Self, StockError> {
        let e = require_object("deps", e)?;
        let target = object(e, "target");
        let mut counts = BTreeMap::new();
        for (name, value) in e.get("counts").and_then(Value::as_object).into_iter().flatten() {
            let n = value.as_i64().and_then(|n| i32::try_from(n).ok()).ok_or_else(|| unreadable("deps", "a count is not a number"))?;
            counts.insert(name.clone(), n);
        }
        let Some(nodes) = e.get("nodes").and_then(Value::as_array) else {
            return Err(unreadable("deps", "it has no nodes"));
        };
        Ok(Self {
            root: int(e, "root"),
            resolves_by_name: boolean(e, "resolves_by_name"),
            prefix: str(e, "prefix"),
            target_name: str(target, "name"),
            target_mode: str(target, "mode"),
            counts,
            renames: StockRename::parse_all(e, "renames"),
            nodes: nodes.iter().map(StockDepNode::parse).collect(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockFile {
    pub path: String,
    pub kind: String,
    pub bytes: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockSkipped {
    pub type_: String,
    pub name: String,
    pub why: String,
}

/// The answer to `extract`: what was (or with a dry run, would be) written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StockExtractResult {
    pub root: String,
    pub name: String,
    pub dry_run: bool,
    pub gdt: String,
    pub entries: usize,
    pub files: Vec<StockFile>,
    pub renames: Vec<StockRename>,
    pub zone: Vec<String>,
    pub skipped: Vec<StockSkipped>,
    pub unresolved: Vec<StockSkipped>,
    pub notes: Vec<String>,
    pub manifest: Option<String>,
}

impl StockExtractResult {
    pub fn parse(e: &Value) -> Result<Self, StockError> {
        let e = require_object("extract", e)?;
        let pairs = |key: &str| -> Vec<StockSkipped> {
            array(e, key).iter().map(|x| StockSkipped { type_: str(x, "type"), name: str(x, "name"), why: str(x, "why") }).collect()
        };
        Ok(Self {
            root: str(e, "root"),
            name: str(e, "name"),
            dry_run: boolean(e, "dry_run"),
            gdt: str(e, "gdt"),
            entries: array(e, "entries").len(),
            files: array(e, "files").iter().map(|x| StockFile { path: str(x, "path"), kind: str(x, "kind"), bytes: long(x, "bytes") }).collect(),
            renames: StockRename::parse_all(e, "renames"),
            zone: strings(e, "zone"),
            skipped: pairs("skipped"),
            unresolved: pairs("unresolved"),
            notes: strings(e, "notes"),
            manifest: opt_str(e, "manifest"),
        })
    }
}

/// What `undo` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockUndoResult {
    pub deleted: usize,
    pub restored: usize,
    pub kept_changed: Vec<String>,
    pub missing: Vec<String>,
}

impl StockUndoResult {
    pub fn parse(e: &Value) -> Result<Self, StockError> {
        let e = require_object("undo", e)?;
        Ok(Self { deleted: array(e, "deleted").len(), restored: array(e, "restored").len(), kept_changed: strings(e, "kept_changed"), missing: strings(e, "missing") })
    }
}

/// An asset's GDT-shaped fields, read-only: what the helper's `describe` returns (nothing is written).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockDescription {
    pub type_: String,
    pub name: String,
    pub zone: String,
    pub zones: Vec<String>,
    /// The deffile the fields belong to ("bulletweapon.gdf"); empty when unknown.
    pub gdf: String,
    pub parent: Option<String>,
    pub fields: Vec<(String, String)>,
    pub unrecoverable: Vec<String>,
    pub supported: bool,
    pub note: Option<String>,
}

impl StockDescription {
    pub fn parse(e: &Value) -> Result<Self, StockError> {
        let e = require_object("describe", e)?;
        Ok(Self {
            type_: str(e, "type"),
            name: str(e, "name"),
            zone: str(e, "zone"),
            zones: strings(e, "zones"),
            gdf: str(e, "gdf"),
            parent: opt_str(e, "parent"),
            fields: array(e, "fields").iter().map(|x| (str(x, "key"), value_text(x))).collect(),
            unrecoverable: array(e, "unrecoverable").iter().map(|x| str(x, "key")).filter(|k| !k.is_empty()).collect(),
            supported: e.get("supported") != Some(&Value::Bool(false)),
            note: opt_str(e, "note"),
        })
    }
}

/// A field's value as text: a string as is, anything else as .NET's `JsonElement.ToString()` wrote it (`True`,
/// `False`, nothing for null, raw JSON otherwise).
fn value_text(field: &Value) -> String {
    match field.get("value") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => if *b { "True" } else { "False" }.to_owned(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// What a `cache` request wrote (the helper's answer, trimmed to what the UI and the checks report).
#[derive(Debug, Clone, PartialEq)]
pub struct StockCacheResult {
    pub warm: bool,
    pub seconds: f64,
    pub bytes: i64,
    pub new_files: usize,
    pub skipped: Vec<String>,
}

impl StockCacheResult {
    /// The manifest was there already: nothing was asked of the helper.
    pub fn already_there() -> Self {
        Self { warm: true, seconds: 0.0, bytes: 0, new_files: 0, skipped: Vec::new() }
    }

    pub fn parse(e: &Value) -> Result<Self, StockError> {
        let e = require_object("cache", e)?;
        let skipped = array(e, "skipped")
            .iter()
            .map(|item| format!("{} {}: {}", str(item, "type"), str(item, "name"), str(item, "why")))
            .collect();
        let new_files = array(e, "files").iter().filter(|f| f.get("new") == Some(&Value::Bool(true))).count();
        Ok(Self {
            warm: boolean(e, "warm"),
            seconds: e.get("seconds").and_then(Value::as_f64).unwrap_or(0.0),
            bytes: long(e, "bytes"),
            new_files,
            skipped,
        })
    }
}
