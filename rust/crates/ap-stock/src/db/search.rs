//! Searching `stock.db` by name: the ranking, the page, the per-kind counts, and the zones of each hit.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params_from_iter, types::Value};

use super::{DbError, StockDb, placeholders};
use crate::sync::CancelToken;
use crate::types::{self, HIDDEN_ENGINE_TYPE};

/// One stock asset in a search result: its engine type and name, and the zones that define it (sorted, definitions of
/// its own first).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockHit {
    pub engine_type: String,
    pub name: String,
    pub zones: Vec<String>,
}

impl StockHit {
    pub fn kind(&self) -> String {
        types::kind_of_engine(&self.engine_type)
    }

    /// The zone the row names: the first that defines the asset itself, else the first that holds it at all.
    pub fn zone(&self) -> &str {
        self.zones.first().map_or("", String::as_str)
    }
}

/// What a stock search asks: the name words (all must be in the name), the kinds to keep (none: every kind) and the
/// page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockQuery {
    pub words: Vec<String>,
    pub kinds: Vec<String>,
    pub limit: usize,
    pub offset: usize,
}

impl StockQuery {
    /// The page size of the Explorer's stock rows ("Show more stock assets" adds this many).
    pub const PAGE_SIZE: usize = 200;

    pub fn new(words: Vec<String>, kinds: Vec<String>) -> Self {
        Self { words, kinds, limit: Self::PAGE_SIZE, offset: 0 }
    }

    /// What identifies the search apart from its page: two queries with the same key ask for the same hits.
    pub fn key(&self) -> String {
        format!("{}|{}", self.words.join(" "), self.kinds.join(","))
    }
}

/// A search's answer: one page of hits, the hits of the kinds asked for, and every kind's count over the words alone
/// (the facets).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StockResult {
    pub items: Vec<StockHit>,
    pub total: usize,
    pub kind_counts: BTreeMap<String, usize>,
}

/// The local assets (kind, name) that hide a stock asset of the same kind and name, compared ignoring case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalOverrides(HashSet<(String, String)>);

impl LocalOverrides {
    pub fn contains(&self, kind: &str, name: &str) -> bool {
        self.0.contains(&(kind.to_owned(), name.to_lowercase()))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// What one stock fetch answered for a search (C# `StockSearchState`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StockSearchState {
    pub key: String,
    pub limit: usize,
    pub result: StockResult,
    pub overrides: LocalOverrides,
    pub asset_count: usize,
}

/// A LIKE pattern for the text as written: underscore and percent are asset-name characters here, not wildcards.
pub fn escape_like(text: &str) -> String {
    text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

impl StockDb {
    /// Assets whose name holds every word, best first (an exact name, then names that start with the first word, then
    /// the shorter, then by name), one page of them, with the count over all of them and each kind's count over the
    /// words alone. Cancelling interrupts the running statement and the search returns [`DbError::Cancelled`].
    pub fn search(&self, query: &StockQuery, cancel: &CancelToken) -> Result<StockResult, DbError> {
        if cancel.is_cancelled() {
            return Err(DbError::Cancelled);
        }
        let db = self.open()?;
        let interrupt = db.get_interrupt_handle();
        let _registration = cancel.on_cancel(move || interrupt.interrupt());
        match self.search_on(&db, query, cancel) {
            Err(DbError::Unreadable(_)) if cancel.is_cancelled() => Err(DbError::Cancelled),
            other => other,
        }
    }

    fn search_on(&self, db: &Connection, query: &StockQuery, cancel: &CancelToken) -> Result<StockResult, DbError> {
        let words: Vec<&str> = query.words.iter().map(String::as_str).filter(|w| !w.is_empty()).collect();
        let (filter, filter_params) = name_filter(&words);

        // Facets: every kind's count over the words, whatever kind is picked.
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        {
            let mut statement = db.prepare(&format!("SELECT type, COUNT(*) FROM asset WHERE {filter} GROUP BY type"))?;
            let rows = statement.query_map(params_from_iter(filter_params.iter()), |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (engine, n) = row?;
                *counts.entry(types::kind_of_engine(&engine)).or_default() += usize::try_from(n).unwrap_or(0);
            }
        }
        if cancel.is_cancelled() {
            return Err(DbError::Cancelled);
        }
        let engine_types = self.engine_types()?;
        let picked: Option<Vec<&String>> = if query.kinds.is_empty() {
            None
        } else {
            Some(engine_types.iter().filter(|t| query.kinds.contains(&types::kind_of_engine(t))).collect())
        };
        let total = if query.kinds.is_empty() {
            counts.values().sum()
        } else {
            counts.iter().filter(|(kind, _)| query.kinds.contains(kind)).map(|(_, n)| *n).sum()
        };
        if picked.as_ref().is_some_and(Vec::is_empty) || query.limit == 0 {
            return Ok(StockResult { items: Vec::new(), total, kind_counts: counts });
        }

        let type_filter = picked.as_ref().map_or_else(String::new, |p| format!(" AND type IN ({})", placeholders(p.len())));
        let first = words.first().copied().unwrap_or("");
        let sql = format!(
            "SELECT id, type, name FROM asset WHERE {filter}{type_filter} \
             ORDER BY CASE WHEN name = ? THEN 0 WHEN name LIKE ? ESCAPE '\\' THEN 1 ELSE 2 END, length(name), name \
             LIMIT ? OFFSET ?"
        );
        let mut params = filter_params;
        if let Some(p) = &picked {
            params.extend(p.iter().map(|t| Value::Text((*t).clone())));
        }
        params.push(Value::Text(first.to_owned()));
        params.push(Value::Text(format!("{}%", escape_like(first))));
        params.push(Value::Integer(i64::try_from(query.limit).unwrap_or(i64::MAX)));
        params.push(Value::Integer(i64::try_from(query.offset).unwrap_or(i64::MAX)));
        let mut rows: Vec<(i64, String, String)> = Vec::new();
        {
            let mut statement = db.prepare(&sql)?;
            let found = statement.query_map(params_from_iter(params.iter()), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            for row in found {
                rows.push(row?);
            }
        }
        if cancel.is_cancelled() {
            return Err(DbError::Cancelled);
        }
        Ok(StockResult { items: with_zones(db, &rows)?, total, kind_counts: counts })
    }

    /// The stock side of a browser search in one call: the page of hits, which of the local assets hide a stock one,
    /// and the index's asset count. `locals` is every local (kind, name) the search shows. 0.4.4 looked at the first
    /// 300 of them only, so a local asset further down the list never hid its stock twin (`ap_lib_fix_*`). An index
    /// that can't be read answers with no stock rows rather than failing the search.
    pub fn search_with_locals(
        &self,
        query: &StockQuery,
        locals: &[(String, String)],
        type_kinds: &[String],
        cancel: &CancelToken,
    ) -> Result<StockSearchState, DbError> {
        let attempt = || -> Result<StockSearchState, DbError> {
            let result = self.search(query, cancel)?;
            let overrides = self.local_overrides(locals)?;
            Ok(StockSearchState {
                key: query.key(),
                limit: query.limit,
                result: narrowed(result, type_kinds),
                overrides,
                asset_count: self.asset_count()?,
            })
        };
        match attempt() {
            Err(DbError::Unreadable(_)) => Ok(StockSearchState { key: query.key(), limit: query.limit, ..StockSearchState::default() }),
            other => other,
        }
    }

    /// Which of `locals` (kind, name) have a stock twin in the index. Names of any number are checked.
    pub fn local_overrides(&self, locals: &[(String, String)]) -> Result<LocalOverrides, DbError> {
        let mut by_kind: HashMap<&str, Vec<String>> = HashMap::new();
        for (kind, name) in locals {
            let names = by_kind.entry(kind.as_str()).or_default();
            if !names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                names.push(name.clone());
            }
        }
        let mut set = HashSet::new();
        for (kind, names) in by_kind {
            for found in self.names_of_kind(kind, &names)? {
                set.insert((kind.to_owned(), found));
            }
        }
        Ok(LocalOverrides(set))
    }
}

/// The facet counts a search shows count only the kinds its `type:` tokens allow (the result is per kind already).
fn narrowed(mut result: StockResult, type_kinds: &[String]) -> StockResult {
    if !type_kinds.is_empty() {
        result.kind_counts.retain(|kind, _| type_kinds.contains(kind));
    }
    result
}

fn name_filter(words: &[&str]) -> (String, Vec<Value>) {
    let mut clauses = vec![format!("type <> '{HIDDEN_ENGINE_TYPE}'")];
    let mut params = Vec::new();
    for word in words {
        clauses.push("name LIKE ? ESCAPE '\\'".to_owned());
        params.push(Value::Text(format!("%{}%", escape_like(word))));
    }
    (clauses.join(" AND "), params)
}

type ZoneRow = (String, bool, bool);

fn with_zones(db: &Connection, rows: &[(i64, String, String)]) -> Result<Vec<StockHit>, DbError> {
    let mut zones: HashMap<i64, Vec<ZoneRow>> = HashMap::new();
    for chunk in rows.chunks(400) {
        let sql = format!(
            "SELECT d.asset_id, z.name, d.nested, z.lang IS NOT NULL FROM def d JOIN zone z ON z.id = d.zone_id WHERE d.asset_id IN ({})",
            placeholders(chunk.len())
        );
        let mut statement = db.prepare(&sql)?;
        let found = statement.query_map(params_from_iter(chunk.iter().map(|r| r.0)), |r| {
            Ok((r.get::<_, i64>(0)?, (r.get::<_, String>(1)?, r.get::<_, i64>(2)? != 0, r.get::<_, i64>(3)? != 0)))
        })?;
        for row in found {
            let (id, zone) = row?;
            zones.entry(id).or_default().push(zone);
        }
    }
    Ok(rows
        .iter()
        .map(|(id, engine_type, name)| StockHit {
            engine_type: engine_type.clone(),
            name: name.clone(),
            zones: ordered_zones(zones.remove(id).unwrap_or_default()),
        })
        .collect())
}

/// Language zones last, then definitions of the asset's own before nested ones, then by name ignoring case.
fn ordered_zones(mut list: Vec<ZoneRow>) -> Vec<String> {
    list.sort_by(|a, b| {
        a.2.cmp(&b.2)
            .then(a.1.cmp(&b.1))
            .then_with(|| compare_ignoring_case(&a.0, &b.0))
    });
    list.into_iter().map(|z| z.0).collect()
}

/// .NET's `StringComparer.OrdinalIgnoreCase`: each char upper-cased, then compared by code unit.
fn compare_ignoring_case(a: &str, b: &str) -> Ordering {
    a.to_uppercase().encode_utf16().cmp(b.to_uppercase().encode_utf16())
}

pub(super) fn zones_of(db: &Connection, engine_type: &str, name: &str) -> Result<Vec<String>, DbError> {
    let id: Option<i64> = db
        .query_row("SELECT a.id FROM asset a WHERE a.type = ? AND a.name = ?", [engine_type, name], |r| r.get(0))
        .optional()?;
    let Some(id) = id else {
        return Ok(Vec::new());
    };
    Ok(with_zones(db, &[(id, engine_type.to_owned(), name.to_owned())])?.into_iter().next().map(|h| h.zones).unwrap_or_default())
}
