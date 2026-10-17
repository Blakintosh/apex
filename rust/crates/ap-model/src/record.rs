//! One asset as the session holds it (C# `AssetRecord`): its header (name, type, parent, GDT), where its body sits in
//! the file, and its values, read from that body the first time anything asks and kept in memory from then on. The
//! values the session started from (`baseline`) are what "changed" is measured against, by one rule shared by the
//! change mark, the journal and the save plan ([`key_differs`]).
//!
//! Records live in the store's arena and are named by [`RecordId`]; a record deleted or dropped by a reload keeps its
//! slot (undo can bring it back), so an id never dangles and never names another asset.

use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

use ap_gdt::edits::{DiskRef, ValueMap};

use crate::history::History;

/// An asset's values: case-insensitive keys in first-seen order, as the GDT reader gives them.
pub type Values = ValueMap<String>;

/// A record in the store. Stable for the session: a deleted record keeps its id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RecordId(pub(crate) u32);

impl RecordId {
    pub fn index(self) -> usize {
        self.0 as usize
    }

    /// The id at `index`, for views and tests that keep plain indices. Only meaningful for the store it came from.
    pub fn from_index(index: usize) -> Self {
        RecordId(u32::try_from(index).unwrap_or(u32::MAX))
    }
}

/// A GDT in the store. Stable for the session: a GDT removed on disk keeps its id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GdtId(pub(crate) u32);

impl GdtId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// A moment on the app's monotonic clock, in milliseconds. The model never reads a clock: every call that needs the
/// time (coalescing typing into one undo step, ordering placement steps against value steps) takes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Timestamp(pub u64);

impl Timestamp {
    /// Milliseconds from `earlier` to `self` (0 when `earlier` is later).
    pub fn since(self, earlier: Timestamp) -> u64 {
        self.0.saturating_sub(earlier.0)
    }
}

/// Where an asset's body sits in its file, as of the file's stamp: the bytes between its braces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BodyRef {
    pub start: usize,
    pub len: usize,
}

/// Two values the user would call the same (C# `AssetQuery.ValuesEqual`): equal ignoring case, or both numbers within
/// 1e-9. Used where the editor compares for display (off-default, compare's differences); what a save writes is
/// decided by [`key_differs`], which is exact. One function, owned by the query module.
pub use crate::query::values_equal;

/// Whether a key's value now differs from the session baseline in a way a save writes: the single rule behind the
/// change mark, the Changed view, the journal's `set` entries and the save plan. `missing` is what an absent key means:
/// the schema default on a root asset (`Some`), nothing on a derived one (`None`: absent means inherited, which is a
/// different line in the GDT whatever the value).
///
/// Values compare exactly. 0.4.4 counted changes with numeric equality but saved by ordinal comparison, so `1` → `1.0`
/// showed no change yet was written (AP-SAVE-32); both now use this.
pub fn key_differs(was: Option<&str>, now: Option<&str>, missing: Option<&str>) -> bool {
    match (was, now) {
        (Some(a), Some(b)) => a != b,
        (None, None) => false,
        (None, Some(v)) | (Some(v), None) => missing != Some(v),
    }
}

/// One key that differs from the baseline: its value then and now (`None`: absent).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyChange {
    pub key: String,
    pub was: Option<String>,
    pub now: Option<String>,
}

/// Every key of `values` that differs from `baseline` by [`key_differs`]: the current keys in their order, then keys
/// only the baseline has.
pub fn changes_between<'m>(
    values: &Values,
    baseline: &Values,
    missing: impl Fn(&str) -> Option<&'m str>,
) -> Vec<KeyChange> {
    let mut out = Vec::new();
    for (key, value) in values.iter() {
        let was = baseline.get(key).map(String::as_str);
        if key_differs(was, Some(value), missing(key)) {
            out.push(KeyChange { key: key.to_owned(), was: was.map(str::to_owned), now: Some(value.clone()) });
        }
    }
    for (key, was) in baseline.iter() {
        if !values.contains_key(key) && key_differs(Some(was), None, missing(key)) {
            out.push(KeyChange { key: key.to_owned(), was: Some(was.clone()), now: None });
        }
    }
    out
}

/// How a record's or block's values are read when first needed: the file's bytes come from the app's
/// [`crate::store::BodySource`].
pub(crate) type Load<'a> = &'a dyn Fn(BodyRef) -> Values;

/// The values of a record or an extension block: read lazily from a body, then kept; plus what the session started
/// from and whether any edit path wrote to them.
#[derive(Debug, Default)]
pub struct Contents {
    pub(crate) body: Option<BodyRef>,
    pub(crate) values: OnceLock<Values>,
    pub(crate) baseline: Option<Values>,
    /// A value was written this session by some edit path (C# `ValuesTouched`). A save diffs only these.
    pub(crate) touched: bool,
}

impl Clone for Contents {
    fn clone(&self) -> Self {
        let values = self.values.get().cloned().map_or_else(OnceLock::new, OnceLock::from);
        Contents { body: self.body, values, baseline: self.baseline.clone(), touched: self.touched }
    }
}

impl Contents {
    /// Contents read from `body` on first use (`None`: an empty body).
    pub(crate) fn on_disk(body: Option<BodyRef>) -> Contents {
        Contents { body, ..Contents::default() }
    }

    /// Contents held in memory from the start (a new asset, a copy).
    pub(crate) fn in_memory(values: Values) -> Contents {
        Contents { values: OnceLock::from(values), ..Contents::default() }
    }

    pub fn is_materialized(&self) -> bool {
        self.values.get().is_some()
    }

    pub fn baseline(&self) -> Option<&Values> {
        self.baseline.as_ref()
    }

    pub fn touched(&self) -> bool {
        self.touched
    }

    /// The values, reading them now if they haven't been (and keeping them).
    pub(crate) fn values(&self, load: Load<'_>) -> &Values {
        self.values.get_or_init(|| self.body.map_or_else(Values::new, load))
    }

    /// The values without keeping them: what is in memory, else a transient read (bulk scans over the corpus must not
    /// hold every asset's values; C# `ScanProperties`).
    pub(crate) fn scan(&self, load: Load<'_>) -> Cow<'_, Values> {
        match self.values.get() {
            Some(v) => Cow::Borrowed(v),
            None => Cow::Owned(self.body.map_or_else(Values::new, load)),
        }
    }

    /// Runs `f` over the values, reading them first if they haven't been.
    pub(crate) fn with_values<R>(&mut self, load: Load<'_>, f: impl FnOnce(&mut Values) -> R) -> R {
        let body = self.body;
        let mut values =
            std::mem::take(&mut self.values).into_inner().unwrap_or_else(|| body.map_or_else(Values::new, load));
        let out = f(&mut values);
        self.values = OnceLock::from(values);
        out
    }

    /// Takes the current values as the baseline unless there is one already (C# `CaptureBaseline`).
    pub(crate) fn capture_baseline(&mut self, load: Load<'_>) {
        if self.baseline.is_none() {
            self.baseline = Some(self.values(load).clone());
        }
    }

    /// Writes (or, for `None`, removes) one key and returns what it held (C# `EditHistory.Set`).
    pub(crate) fn set(&mut self, key: &str, value: Option<&str>, load: Load<'_>) -> Option<String> {
        self.touched = true;
        self.with_values(load, |values| {
            let before = values.get(key).cloned();
            match value {
                Some(v) => values.insert(key, v.to_owned()),
                None => {
                    values.remove(key);
                }
            }
            before
        })
    }

    /// Replaces every value (Underive, Discard, a reload).
    pub(crate) fn replace(&mut self, values: Values) {
        self.values = OnceLock::from(values);
    }

    /// Forgets the values read so the next use reads them again; a record with no body keeps them (they are all
    /// there is).
    pub(crate) fn drop_materialized(&mut self) {
        if self.body.is_some() {
            self.values = OnceLock::new();
        }
    }

    /// After a save wrote it (or a reload re-read it): what the file holds is what "changed" is measured against.
    pub(crate) fn rebase(&mut self, saved: Option<Values>) {
        if let Some(saved) = saved
            && self.is_materialized()
        {
            self.baseline = Some(saved);
        }
    }

    /// The keys that differ from the baseline (none before a baseline exists or the values are read).
    pub(crate) fn changes<'m>(&self, missing: impl Fn(&str) -> Option<&'m str>) -> Vec<KeyChange> {
        match (self.values.get(), &self.baseline) {
            (Some(values), Some(baseline)) => changes_between(values, baseline, missing),
            _ => Vec::new(),
        }
    }
}

/// One asset in the session.
#[derive(Debug)]
pub struct Record {
    pub(crate) name: String,
    /// A root's type from its header; a derived asset's resolved from its root ancestor (`unknown` when unresolved).
    pub(crate) type_name: Arc<str>,
    pub(crate) parent: Option<String>,
    pub(crate) gdt: GdtId,
    /// The asset in its GDT as of the file's stamp; `None` for an asset this session made and hasn't saved. A rename
    /// changes `name` but not this, which is how a save finds the asset to rename.
    pub(crate) disk: Option<DiskRef>,
    pub(crate) contents: Contents,
    pub(crate) history: History,
    /// In its GDT (not deleted, not dropped by a reload).
    pub(crate) live: bool,
    /// Has unsaved changes (C# `HasSessionEdits`): a reload keeps its values, and a GDT deleted on disk keeps it.
    pub(crate) session_edits: bool,
    /// The engine type and name of the shipped asset this record stands for; `None` for an asset of a GDT. A stock
    /// record is in no GDT's list, no name index and no iteration of the session's assets (`store::stock`).
    pub(crate) stock: Option<Box<(String, String)>>,
}

impl Record {
    pub(crate) fn new(
        name: String,
        type_name: Arc<str>,
        parent: Option<String>,
        gdt: GdtId,
        contents: Contents,
    ) -> Self {
        Record {
            name,
            type_name,
            parent,
            gdt,
            disk: None,
            contents,
            history: History::default(),
            live: true,
            session_edits: false,
            stock: None,
        }
    }

    /// The shipped asset this record stands for, as (engine type, name in the zone); `None` for a GDT asset.
    pub fn stock(&self) -> Option<(&str, &str)> {
        self.stock.as_deref().map(|(engine, name)| (engine.as_str(), name.as_str()))
    }

    pub fn is_stock(&self) -> bool {
        self.stock.is_some()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn type_name(&self) -> &str {
        &self.type_name
    }

    pub fn parent(&self) -> Option<&str> {
        self.parent.as_deref()
    }

    pub fn is_derived(&self) -> bool {
        self.parent.is_some()
    }

    pub fn gdt(&self) -> GdtId {
        self.gdt
    }

    pub fn disk(&self) -> Option<&DiskRef> {
        self.disk.as_ref()
    }

    /// Made this session and not saved yet.
    pub fn is_new(&self) -> bool {
        self.disk.is_none()
    }

    pub fn is_live(&self) -> bool {
        self.live
    }

    pub fn has_session_edits(&self) -> bool {
        self.session_edits
    }

    pub fn is_materialized(&self) -> bool {
        self.contents.is_materialized()
    }

    pub fn baseline(&self) -> Option<&Values> {
        self.contents.baseline()
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    /// A root asset whose type isn't the one its GDT's header names (C# `GdtSavePlanner.TypeChanged`).
    pub fn type_changed(&self) -> bool {
        self.parent.is_none()
            && matches!(&self.disk, Some(DiskRef { parent: None, gdf_type: Some(on_disk), .. })
                if !ap_gdt::edits::eq_ignore_case(on_disk, &self.type_name))
    }

    /// The header differs from the file's: renamed, re-parented or retyped this session.
    pub fn header_edited(&self) -> bool {
        match &self.disk {
            Some(d) => d.name != self.name || d.parent != self.parent || self.type_changed(),
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_equal_ignores_case_and_number_spelling() {
        assert!(values_equal("Abc", "aBC"));
        assert!(values_equal("1", "1.0"));
        assert!(values_equal(" 1e3 ", "1000"));
        assert!(!values_equal("1", "2"));
        assert!(!values_equal("x", "1"));
    }

    #[test]
    fn key_differs_is_exact_and_knows_what_missing_means() {
        assert!(key_differs(Some("1"), Some("1.0"), None));
        assert!(!key_differs(Some("1"), Some("1"), None));
        // A root's missing key is its default.
        assert!(!key_differs(None, Some("0"), Some("0")));
        assert!(key_differs(None, Some("0.0"), Some("0")));
        assert!(!key_differs(Some("0"), None, Some("0")));
        // A derived asset's missing key inherits: gaining or losing it is a change whatever the value.
        assert!(key_differs(None, Some("0"), None));
        assert!(key_differs(Some("0"), None, None));
        assert!(!key_differs(None, None, None));
    }

    #[test]
    fn contents_read_once_and_set_reports_the_old_value() {
        let load: Load<'_> = &|_| [("a", "1".to_owned())].into_iter().collect();
        let mut c = Contents::on_disk(Some(BodyRef { start: 0, len: 3 }));
        assert!(!c.is_materialized());
        assert_eq!(c.scan(load).get("A").map(String::as_str), Some("1"));
        assert!(!c.is_materialized(), "a scan keeps nothing");
        c.capture_baseline(load);
        assert!(c.is_materialized());
        assert_eq!(c.set("a", Some("2"), load).as_deref(), Some("1"));
        assert!(c.touched());
        assert_eq!(c.set("b", None, load), None);
        let changes = c.changes(|_| None);
        assert_eq!(changes, vec![KeyChange { key: "a".into(), was: Some("1".into()), now: Some("2".into()) }]);
        c.drop_materialized();
        assert!(!c.is_materialized());
    }
}
