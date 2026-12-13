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

use super::form::{ExtSlot, FormProp, Line, PropState, View};
use super::{AssetEditor, EditorEvent};
use crate::clock;

/// One probe for the app: it reads a consumer's file again only when the file changes (AP-EXT-08).
fn probe() -> &'static ap_ext::consumer::ConsumerProbe {
    static PROBE: std::sync::OnceLock<ap_ext::consumer::ConsumerProbe> = std::sync::OnceLock::new();
    PROBE.get_or_init(ap_ext::consumer::ConsumerProbe::new)
}

/// An extension that is off for the asset: the line that leads the form, and the switch Turn on sets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Off {
    pub text: String,
    /// The switch's row in the form.
    pub switch: usize,
}

/// What the asset's extensions add around the deffile's lines (AP-EXT-08, -16).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Decor {
    pub off: Vec<Off>,
    /// The notice lines under each extension section's header (form section), while the extension is on.
    pub notices: HashMap<usize, Vec<String>>,
    /// The extensions with an export that are on: (id, the command's name).
    pub exports: Vec<(String, String)>,
}

/// The form's lines with the off lines first (the plain form only) and each notice under its section's heading. A
/// section with no rows under its heading (folded, emptied by a filter) shows no notice. A form a filter has emptied
/// gets no off line either: the list is then empty, so it says that nothing matches, where a lone off line left the
/// pane blank.
pub(super) fn decorate(lines: Vec<Line>, decor: &Decor, view: View) -> Vec<Line> {
    if decor.off.is_empty() && decor.notices.is_empty() {
        return lines;
    }
    let mut out = Vec::with_capacity(lines.len() + decor.off.len());
    if view == View::All && !lines.is_empty() {
        out.extend((0..decor.off.len()).map(Line::Off));
    }
    for (k, line) in lines.iter().enumerate() {
        out.push(line.clone());
        if let Line::Section(s) = line
            && lines.get(k + 1).is_some_and(|next| !matches!(next, Line::Section(_)))
            && let Some(notices) = decor.notices.get(s)
        {
            out.extend((0..notices.len()).map(|n| Line::Notice(*s, n)));
        }
    }
    out
}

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

    /// The off lines, notices and exports for the asset's form. `root` is the BO3 install the consumer check reads.
    pub fn decor(&self, form: &super::form::Form, root: Option<&std::path::Path>) -> Decor {
        let mut decor = Decor::default();
        for (i, schema) in self.ext.schemas.iter().enumerate() {
            let manifest = &schema.manifest;
            if !self.ext.is_on(i) {
                let switch = schema.enabled_by().and_then(|k| form.find(k)).filter(|&p| form.props[p].ext.is_some());
                if let (Some(text), Some(switch)) = (manifest.off_notice.as_ref(), switch) {
                    decor.off.push(Off { text: text.clone(), switch });
                }
                continue;
            }
            if let Some(export) = &manifest.export {
                decor.exports.push((manifest.id.clone(), export.command.clone()));
            }
            let sections = form.sections.iter().enumerate().filter(|(_, s)| {
                s.extension.as_deref().is_some_and(|id| ap_gdf::ci::eq_ignore_case(id, schema.id()))
            });
            for (k, ((s, _), section)) in sections.zip(&schema.sections).enumerate() {
                let mut lines = Vec::new();
                if k == 0
                    && let Some(n) = probe().notice_for(manifest, root)
                {
                    lines.push(n.to_owned());
                }
                lines.extend(section.notice.clone());
                if !lines.is_empty() {
                    decor.notices.insert(s, lines);
                }
            }
        }
        decor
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
    /// Turn on (an off line, AP-EXT-08): the switch goes on as if clicked, one undo step, and the keyboard lands on
    /// the switch.
    pub(super) fn turn_on(&mut self, off: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(switch) = self.ext_decor.off.get(off).map(|o| o.switch) else { return };
        self.write_extension(switch, Some("1".to_owned()), false, window, cx);
        let key = self.form.props[switch].def.key.clone();
        self.go_to_property(&key, window, cx);
    }

    /// The export of extension `id` for the open asset, copied: the status says how many values went (AP-EXT-16).
    pub fn copy_export(&mut self, id: &str, cx: &mut Context<Self>) {
        let name = self.header.name.to_string();
        let ext = AssetExtensions::read(&self.document.read(cx).store, self.id, self.ext_schemas.clone());
        let Some(i) = ext.index_of(id).filter(|&i| ext.is_on(i)) else { return };
        let Some(text) = ext.export_text(i, &name) else { return };
        let manifest = ext.schemas[i].manifest.clone();
        let Some(export) = manifest.export.as_ref() else { return };
        let status = ap_ext::export::copied_status(export, manifest.display_title(), &name, &text);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.emit(EditorEvent::Status(status.into()));
        // The export lands on the clipboard: the header says so where the user is looking.
        self.confirm(super::transient::COPIED, cx);
    }

    /// The extensions with an export that are on for the asset: (id, command name, tooltip) (the palette's `>` list).
    pub fn palette_exports(&self) -> Vec<(String, String)> {
        self.ext_decor.exports.clone()
    }

    /// The tooltip of an extension section's header: where it comes from, its version, the `.gdtx`, its notes (AP-EXT-09).
    pub(super) fn extension_tip_of(&self, id: &str, cx: &App) -> Option<String> {
        let schema = self.ext_schemas.iter().find(|s| ap_gdf::ci::eq_ignore_case(s.id(), id))?;
        let store = &self.document.read(cx).store;
        let sidecar = ap_model::sidecar::path_for(std::path::Path::new(store.gdt(store.record(self.id).gdt()).file_name()));
        let name = sidecar.file_name()?.to_string_lossy().into_owned();
        Some(ap_ext::asset::extension_tip(&schema.manifest, &name))
    }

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
                self.refresh(window, cx);
                self.keep_in_set(i);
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
    use super::*;

    #[test]
    fn ap_ext_08_off_lines_lead_the_plain_form_and_notices_sit_under_a_shown_heading() {
        let decor = Decor {
            off: vec![Off { text: "off".into(), switch: 0 }],
            notices: HashMap::from([(1, vec!["a".to_owned(), "b".to_owned()])]),
            exports: Vec::new(),
        };
        let lines = vec![Line::Section(0), Line::Prop(0), Line::Section(1), Line::Prop(1)];
        let plain = decorate(lines.clone(), &decor, View::All);
        assert_eq!(
            plain,
            [Line::Off(0), Line::Section(0), Line::Prop(0), Line::Section(1), Line::Notice(1, 0), Line::Notice(1, 1), Line::Prop(1)]
        );
        assert_eq!(decorate(lines, &decor, View::Set)[0], Line::Section(0), "no off line outside the plain form");
        assert!(decorate(Vec::new(), &decor, View::All).is_empty(), "a form a filter emptied stays empty, so it says so");
        let folded = decorate(vec![Line::Section(0), Line::Section(1)], &decor, View::All);
        assert!(!folded.iter().any(|l| matches!(l, Line::Notice(..))), "a heading with nothing under it shows no notice");
        let last = decorate(vec![Line::Section(1)], &decor, View::All);
        assert!(!last.iter().any(|l| matches!(l, Line::Notice(..))));
    }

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
