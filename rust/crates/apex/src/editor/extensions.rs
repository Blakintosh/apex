//! The form's extension rows (AP-EXT-07, -09, -11, -12): each row's state read from the asset's block in its GDT's
//! `.gdtx` (own, else the nearest ancestor's, else the manifest default), hidden while the extension is off or a rule
//! hides it, and edits written back with ap-ext's rules (a value brought back to what it inherits drops its copy).

use std::collections::HashMap;
use std::sync::Arc;

use ap_ext::manifest::Item;
use ap_ext::{AssetExtensions, ExtensionSchema};
use ap_gdt::edits::fold_key;
use ap_model::record::RecordId;
use ap_model::store::{AssetStore, EditOutcome};
use ap_model::validate::Lookup;
use titanium::prelude::*;

use super::form::{ExtSlot, FormProp, PropState};
use super::{AssetEditor, EditorEvent, View};
use crate::clock;

/// An asset's extensions as the form reads them once per recompute.
pub(super) struct Read {
    ext: AssetExtensions,
    /// Whether each row shows (by folded key): its extension is on and no rule hides it.
    visible: HashMap<String, bool>,
}

impl Read {
    pub fn new(store: &AssetStore, id: RecordId, schemas: Arc<Vec<ExtensionSchema>>) -> Self {
        let ext = AssetExtensions::read(store, id, schemas);
        let mut visible = HashMap::new();
        for (i, schema) in ext.schemas.iter().enumerate() {
            let vis = ext.visibility(i);
            for (section, (_, rows)) in schema.sections.iter().zip(&vis.sections) {
                for (item, shown) in section.items().into_iter().zip(rows) {
                    visible.insert(fold_key(item.key()).into_owned(), *shown);
                }
            }
        }
        Read { ext, visible }
    }

    /// `prop`'s state, and the value the asset holds itself (for the Set view).
    pub fn state(&self, prop: &FormProp, _slot: ExtSlot, lookup: &dyn Lookup) -> (PropState, Option<String>) {
        let Some((i, item)) = self.ext.item(&prop.def.key) else { return (PropState::default(), None) };
        let block = &self.ext.blocks[i];
        let value = block.value(item);
        let baseline = block.baseline_value(item);
        let hidden = !self.visible.get(fold_key(&prop.def.key).as_ref()).copied().unwrap_or(true);
        let problem = if hidden {
            None
        } else {
            match item {
                Item::Field(f) => ap_ext::asset::field_problem(f, &value, lookup),
                Item::List(list) => ap_ext::table::validate(list, &ap_ext::records::split(&value), lookup).table,
            }
        };
        let state = PropState {
            value: value.clone(),
            own: block.holds(item),
            parent: block.parent_value(item).map(str::to_owned),
            was: (baseline != value).then_some(baseline),
            problem,
            hidden,
            disabled: false,
            options: None,
            labels: None,
        };
        (state, block.own(item))
    }
}

impl AssetEditor {
    /// Writes extension row `i` (`None` takes the asset's own value away, so it inherits): a field through
    /// `write_field`, a record table's rows (joined) through `write_records`, one undo step each (AP-UNDO-11).
    pub(super) fn write_extension(
        &mut self,
        i: usize,
        value: Option<String>,
        continuous: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(slot) = self.form.props[i].ext else { return };
        let def = self.form.props[i].def.clone();
        let (id, now, schemas) = (self.id, clock::now(), self.ext_schemas.clone());
        let result: Result<(bool, Option<String>), String> = self.document.update(cx, |d, _| {
            let ext = AssetExtensions::read(&d.store, id, schemas);
            let Some((x, item)) = ext.item(&def.key) else { return Ok((false, None)) };
            let extension = ext.schemas[x].id().to_owned();
            match (value.as_deref(), item) {
                (None, Item::List(list)) => {
                    let writes = ap_ext::asset::record_writes(&ext.blocks[x].own, list, &[]);
                    d.store.apply_extension_step(id, &extension, &writes, false, None, now).map(|c| (!c.is_empty(), None))
                }
                (None, Item::Field(_)) => d
                    .store
                    .apply_extension_step(id, &extension, &[(def.key.clone(), None)], false, None, now)
                    .map(|c| (!c.is_empty(), None)),
                (Some(v), Item::List(_)) => {
                    let w = ap_ext::asset::write_records(&mut d.store, &ext, &def.key, v, continuous, now)?;
                    let note = (w.shown != v && !w.changes.is_empty()).then(|| {
                        let parent = d.store.record(id).parent().unwrap_or_default().to_owned();
                        ap_ext::asset::inherits_again_status(&def.label, &parent)
                    });
                    Ok((!w.changes.is_empty(), note))
                }
                (Some(v), Item::Field(_)) => ap_ext::asset::write_field(&mut d.store, &ext, &def.key, v, continuous, now)
                    .map(|o| (!matches!(o, EditOutcome::Unchanged), None)),
            }
        });
        let _ = slot;
        match result {
            Err(message) => cx.emit(EditorEvent::Status(message.into())),
            Ok((false, _)) => self.sync_widgets(window, cx),
            Ok((true, note)) => {
                self.sticky.insert(i);
                if self.view == View::Set {
                    self.revealed.insert(i);
                }
                self.refresh(window, cx);
                self.document.update(cx, |_, cx| cx.notify());
                cx.emit(EditorEvent::Edited);
                if let Some(note) = note {
                    cx.emit(EditorEvent::Status(note.into()));
                }
            }
        }
    }

    /// What Ctrl+Z or Ctrl+Y says after a step on a record table (AP-UNDO-06, AP-TBL-51): "Undid Kick patterns row
    /// 2", "… rows 1 and 3", "…, 4 rows", "adding row 3 to Kick patterns", "removing row 3 from Kick patterns".
    /// `None` when the step isn't one table's.
    pub(super) fn table_history_text(&self, undo: bool, changes: &[ap_model::history::PropertyChange]) -> Option<String> {
        let first = changes.first()?;
        let ext = first.extension.as_deref()?;
        let list = self.ext_schemas.iter().find(|s| ap_gdf::ci::eq_ignore_case(s.id(), ext))?.list_of(&first.key)?;
        let mut numbers = Vec::new();
        for c in changes {
            if c.extension.as_deref() != Some(ext) {
                return None;
            }
            numbers.push((list.number_of(&c.key)?, c.before.is_some(), c.after.is_some()));
        }
        Some(rows_text(undo, &list.def.label, numbers))
    }
}

/// "Undid Kick patterns row 2" and its kin: `rows` are (row number, had a value, has one) per changed key.
pub(super) fn rows_text(undo: bool, label: &str, mut numbers: Vec<(u32, bool, bool)>) -> String {
    {
        numbers.sort_unstable();
        let verb = if undo { "Undid" } else { "Redid" };
        let what = match numbers.as_slice() {
            [(n, true, true)] => format!("{label} row {n}"),
            [(a, true, true), (b, true, true)] => format!("{label} rows {a} and {b}"),
            all if all.iter().all(|(_, b, a)| *b && *a) => format!("{label}, {} rows", all.len()),
            // A row in or out: the rows from it down are rewritten, so the first number changed is that row.
            all => {
                let n = all[0].0;
                match all.iter().find(|(_, b, a)| b != a) {
                    Some((_, false, true)) => format!("adding row {n} to {label}"),
                    Some((_, true, false)) => format!("removing row {n} from {label}"),
                    _ => label.to_owned(),
                }
            }
        };
        format!("{verb} {what}")
    }
}

#[cfg(test)]
mod tests {
    use super::rows_text;

    #[test]
    fn ap_undo_06_a_record_table_step_reads_by_its_rows() {
        let l = "Kick patterns";
        assert_eq!(rows_text(true, l, vec![(2, true, true)]), "Undid Kick patterns row 2");
        assert_eq!(rows_text(false, l, vec![(3, true, true), (1, true, true)]), "Redid Kick patterns rows 1 and 3");
        assert_eq!(rows_text(true, l, vec![(1, true, true), (2, true, true), (4, true, true)]), "Undid Kick patterns, 3 rows");
        assert_eq!(rows_text(true, l, vec![(3, false, true), (4, false, true)]), "Undid adding row 3 to Kick patterns");
        assert_eq!(rows_text(false, l, vec![(3, true, false)]), "Redid removing row 3 from Kick patterns");
    }
}
