//! A value in named parts (AP-PROP-24): an extension field's `parts` drawn as a label line and a row per part, each part
//! the form's own editor for its kind (the cells' editors). The stored value is one comma-joined text: a part's edit
//! writes that part alone (ap-ext's `parts::set`), a comma list typed or pasted into a part fills the parts as one undo
//! step, and ↑/↓ walk the parts before they fall through to the form's rows. ap-ext's `parts` holds the rules.

use ap_ext::parts::{self, Fill};
use ap_gdf::PropertyDef;
use titanium::actions::FocusHandle;
use titanium::prelude::*;

use super::{AssetEditor, EditorEvent};
use crate::cells::{self, Cell, CellOutcome, Look};

/// A compound row's part label as drawn and named (AP-PROP-73, AP-PROP-24). Some deffiles pad their part labels with
/// brackets to fake a layout of their own (xmodel's `[ Detail ]`, `Multipliers: [ Detail ]`): a bracket group that is
/// the whole label or ends it loses its brackets and the padding inside them. A label with brackets anywhere else is
/// left as written, and so is one whose brackets hold nothing.
pub(crate) fn clean_part_label(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(body) = trimmed.strip_suffix(']') else { return raw.to_owned() };
    let Some(open) = body.rfind('[') else { return raw.to_owned() };
    let inner = body[open + 1..].trim();
    if inner.is_empty() || inner.contains(']') {
        return raw.to_owned();
    }
    match body[..open].trim_end() {
        "" => inner.to_owned(),
        before => format!("{before} {inner}"),
    }
}

/// A property's name as the form says it: its label, with a vector part's label cleaned (`Cull Out Diameter
/// Performance`, not `Cull Out Diameter [ Performance ]`). What the part's field is called for assistive technology,
/// in the palette's `@` list and in undo's status line.
pub(crate) fn part_name(def: &PropertyDef) -> String {
    match def.vector_part.as_deref() {
        Some(part) if def.label.ends_with(part) => {
            let title = def.label[..def.label.len() - part.len()].trim_end();
            // A range's ends read Minimum and Maximum, not the deffile's X and Y (bounds.rs).
            let clean = match super::bounds::part_label(def) {
                Some(bound) if title.is_empty() => bound.to_owned(),
                Some(bound) => bound.to_lowercase(),
                None => clean_part_label(part),
            };
            if title.is_empty() { clean } else { format!("{title} {clean}") }
        }
        _ => def.label.clone(),
    }
}

/// One parts row's view state: the editors of its parts.
#[derive(Default)]
pub(super) struct PartsRow {
    cells: Vec<Built>,
    /// What a list that didn't fit said, on the part it was pasted into, until the value moves.
    refused: Option<(usize, String)>,
}

struct Built {
    cell: Cell,
    _sub: Option<Subscription>,
    /// The text the editor was last brought to.
    shown: Option<String>,
}

/// The height of a parts row: the label line and a line per part (the form's rows are 32 px).
pub fn row_height(parts: usize) -> f32 {
    32. * (1 + parts) as f32
}

/// The part ↑/↓ moves to from part `k` of `count`; `None` at either end, where the key goes on to the form's rows.
pub fn walk(k: usize, count: usize, down: bool) -> Option<usize> {
    if down { (k + 1 < count).then_some(k + 1) } else { k.checked_sub(1) }
}

/// What a part's edit does to the value: typed text with a comma is a list to fill the parts with, anything else is
/// that part's new text (AP-PROP-24).
pub fn plan(value: &str, k: usize, text: &str, defs: &[PropertyDef], label: &str) -> Fill {
    if text.contains(',') {
        parts::fill_from(value, k, text, defs, label)
    } else {
        Fill::Value(parts::set(value, k, text, defs))
    }
}

/// Part `k` of `value` as its editor shows it.
pub fn part_of(value: &str, k: usize) -> String {
    parts::cell(&parts::split(value), k).to_owned()
}

/// Whether a part's mark is ↶ (it differs from the session baseline) and the text it was (`None`: unchanged).
pub fn part_was(baseline: Option<&str>, value: &str, k: usize) -> Option<String> {
    let was = part_of(baseline?, k);
    (was != part_of(value, k)).then_some(was)
}

impl AssetEditor {
    /// The parts of row `p`, when it is a field made of them.
    pub(super) fn parts_defs(&self, p: usize) -> Option<Vec<PropertyDef>> {
        let prop = self.form.props.get(p)?;
        let slot = prop.ext.filter(|s| !s.list)?;
        let parts = self.ext_schemas.get(slot.schema)?.field(&prop.def.key)?.parts.clone()?;
        (!parts.is_empty()).then_some(parts)
    }

    /// How many parts row `p` has, when it is a field made of them.
    pub(super) fn parts_count(&self, p: usize) -> Option<usize> {
        let prop = self.form.props.get(p)?;
        let slot = prop.ext.filter(|s| !s.list)?;
        let n = self.ext_schemas.get(slot.schema)?.field(&prop.def.key)?.parts.as_ref()?.len();
        (n > 0).then_some(n)
    }

    /// Makes the editors of row `p`'s parts if it has parts and they aren't made. True when it is a row of parts.
    pub(super) fn ensure_parts(&mut self, p: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(defs) = self.parts_defs(p) else { return false };
        if self.parts.get(&p).is_some_and(|r| r.cells.len() == defs.len()) {
            return true;
        }
        let value = self.states.get(p).map(|s| s.value.clone()).unwrap_or_default();
        let document = self.document.clone();
        let mut built = Vec::with_capacity(defs.len());
        for (k, def) in defs.iter().enumerate() {
            let (cell, sub) = cells::make(def, &part_of(&value, k), &document, window, cx, move |this: &mut Self, outcome, window, cx| {
                this.part_edited(p, k, outcome, window, cx);
            });
            cells::allow_list_paste(&cell, cx);
            built.push(Built { cell, _sub: sub, shown: None });
        }
        self.parts.entry(p).or_default().cells = built;
        true
    }

    /// The editor of part `k` of row `p`, if it has one.
    fn part_focus(&self, p: usize, k: usize, cx: &App) -> Option<FocusHandle> {
        cells::focus_handle(&self.parts.get(&p)?.cells.get(k)?.cell, cx)
    }

    /// The keyboard goes to part `k` of row `p`.
    pub(super) fn focus_part(&mut self, p: usize, k: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(p);
        if let Some(focus) = self.part_focus(p, k, cx) {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    /// The first part's editor stands for the row (a click on the label, Tab into the row).
    pub(super) fn first_part_focus(&self, p: usize, cx: &App) -> Option<FocusHandle> {
        self.part_focus(p, 0, cx)
    }

    /// The row and part whose editor holds the keyboard.
    pub(super) fn focused_part(&self, window: &Window, cx: &App) -> Option<(usize, usize)> {
        self.parts.iter().find_map(|(&p, row)| {
            row.cells.iter().position(|b| cells::has_focus(&b.cell, window, cx)).map(|k| (p, k))
        })
    }

    /// ↑/↓ inside a value in parts: the next part. False at either end, so the key goes on to the form's rows.
    pub(super) fn walk_part(&mut self, p: usize, k: usize, down: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(to) = walk(k, self.parts.get(&p).map_or(0, |r| r.cells.len()), down) else { return false };
        if self.part_focus(p, to, cx).is_none() {
            return false;
        }
        self.focus_part(p, to, window, cx);
        true
    }

    /// The last part takes the keyboard (↑ into the row from below).
    pub(super) fn focus_last_part(&mut self, p: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(last) = self.parts.get(&p).and_then(|r| r.cells.len().checked_sub(1)) {
            self.focus_part(p, last, window, cx);
        }
    }

    /// Typing in a part's editor is thrown away (Ctrl+Z, Esc): true when there was some.
    pub(super) fn discard_part_typing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.parts.values().any(|row| row.cells.iter().any(|b| cells::discard_typing(&b.cell, window, cx)))
    }

    /// Every editor shows the stored value again at the next draw.
    pub(super) fn resync_parts(&mut self) {
        for row in self.parts.values_mut() {
            for b in &mut row.cells {
                b.shown = None;
            }
        }
    }

    /// A part's editor reported what the user did.
    fn part_edited(&mut self, p: usize, k: usize, outcome: CellOutcome, window: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            CellOutcome::Write { value, continuous } => self.apply_part(p, k, &value, continuous, window, cx),
            // A number field that was given a comma list: it fills the parts instead.
            CellOutcome::List(text) if parts::is_list_paste(&text) => self.apply_part(p, k, &text, false, window, cx),
            CellOutcome::List(text) => cx.emit(EditorEvent::Status(format!("‘{text}’ is not a number").into())),
            CellOutcome::Resync => self.resync_parts(),
            CellOutcome::Follow(name) => {
                let ref_type = self.parts_defs(p).and_then(|d| d.get(k).map(|d| d.ref_type.clone())).unwrap_or_default();
                if let Some(id) = self.document.read(cx).store.find_typed(&ref_type, &name) {
                    cx.emit(EditorEvent::Open(id));
                }
            }
            CellOutcome::Status(text) => cx.emit(EditorEvent::Status(text.into())),
        }
        cx.notify();
    }

    /// Part `k` of row `p` takes `text`: that part alone is written, or a comma list fills the parts as one step. A list
    /// that doesn't fit changes nothing and says so on the part.
    fn apply_part(&mut self, p: usize, k: usize, text: &str, continuous: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(defs) = self.parts_defs(p) else { return };
        let (value, label) = (self.states[p].value.clone(), self.form.props[p].def.label.clone());
        match plan(&value, k, text, &defs, &label) {
            Fill::Value(next) => {
                if let Some(row) = self.parts.get_mut(&p) {
                    row.refused = None;
                }
                if next != value {
                    self.write(p, Some(next), continuous, window, cx);
                }
            }
            Fill::Refused(message) => {
                if let Some(row) = self.parts.get_mut(&p) {
                    row.refused = Some((k, message.clone()));
                }
                cx.emit(EditorEvent::Status(message.into()));
            }
        }
        self.resync_parts();
    }

    /// ↶ beside a part: that part goes back to what it was when the session began, the others stay.
    fn undo_part(&mut self, p: usize, k: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(defs) = self.parts_defs(p) else { return };
        let Some(was) = self.states[p].was.clone() else { return };
        let next = parts::set(&self.states[p].value, k, &part_of(&was, k), &defs);
        self.write(p, Some(next), false, window, cx);
    }

    /// ↑ beside a part: that part takes the parent's.
    fn use_parent_part(&mut self, p: usize, k: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(defs) = self.parts_defs(p) else { return };
        let Some(parent) = self.states[p].parent.clone() else { return };
        let next = parts::set(&self.states[p].value, k, &part_of(&parent, k), &defs);
        self.write(p, Some(next), false, window, cx);
    }

    /// Row `p` drawn as its parts, when it has them: the label line (the whole value's ⚠ and ↶), then a row per part.
    pub(super) fn parts_row(&mut self, p: usize, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let defs = self.parts_defs(p)?;
        self.ensure_parts(p, window, cx);
        let column = self.label_column(window);
        let st = self.states[p].clone();
        let def = self.form.props[p].def.clone();
        let problems = {
            let doc = self.document.read(cx);
            let lookup = super::RefLookup { store: &doc.store, shipped: &doc.shipped };
            parts::problems(&defs, &st.value, &lookup)
        };
        let disabled = if self.stock.is_some() || st.disabled { Some(self.disabled_reason(p)) } else { None };
        let inherited = !st.own && st.parent.is_some();
        let read_only = self.stock.is_some();
        let this = cx.entity();

        let mut head = PropertyRow::new(("prop", p), def.label.clone(), column)
            .tip(def.key.clone(), def.description.clone(), def.default.clone())
            .problem(parts::summary(&problems))
            .inherited(inherited)
            .selected(self.selected == Some(p))
            .on_select({
                let this = this.clone();
                move |_, cx| this.update(cx, |e, cx| e.select(p, cx))
            })
            .no_strike();
        // A jump to the field flashes its label line (transient.rs).
        if let Some(pulse) = self.row_flash(p) {
            head = head.flash(pulse);
        }
        if read_only {
            head = head.read_only(self.disabled_text());
        } else if let Some(reason) = &disabled {
            head = head.disabled(reason.clone());
        }
        if let Some(was) = &st.was {
            let undo = this.clone();
            head = head.changed(was.clone()).on_undo(move |window, cx| undo.update(cx, |e, cx| e.undo_row(p, window, cx)));
        } else if st.overrides() {
            let up = this.clone();
            head = head
                .parent_value(st.parent.clone().unwrap_or_default())
                .on_use_parent(move |window, cx| up.update(cx, |e, cx| e.use_parent(p, window, cx)));
        }

        let refused = self.parts.get(&p).and_then(|r| r.refused.clone());
        let look = Look { inherited, disabled: disabled.clone(), can_follow: true, switch: false, name: None };
        let mut rows = vstack().child(head);
        for (k, part) in defs.iter().enumerate() {
            let value = part_of(&st.value, k);
            let Some(built) = self.parts.get_mut(&p).and_then(|r| r.cells.get_mut(k)) else { continue };
            if built.shown.as_deref() != Some(value.as_str()) {
                cells::sync(&built.cell, part, &value, &Look { can_follow: !value.is_empty(), ..look.clone() }, window, cx);
                built.shown = Some(value.clone());
            }
            let toggle = this.clone();
            let editor = cells::element(&built.cell, ("part-toggle", p * 1000 + k), &value, &look, move |on, window, cx| {
                let value = if on { "1" } else { "0" }.to_owned();
                toggle.update(cx, |e, cx| e.part_edited(p, k, CellOutcome::Write { value, continuous: false }, window, cx));
            });
            let message = match &refused {
                Some((at, message)) if *at == k => Some(message.clone()),
                _ => problems.iter().find(|(at, _)| *at == Some(k)).map(|(_, m)| m.clone()),
            };
            let mut row = PropertyRow::new(("part", p * 1000 + k), clean_part_label(&part.label), column)
                .tip(part.key.clone(), part.description.clone(), part.default.clone())
                .problem(message)
                .inherited(inherited)
                .selected(self.selected == Some(p))
                .editor_element(editor)
                .no_strike()
                .on_select({
                    let this = this.clone();
                    move |_, cx| this.update(cx, |e, cx| e.select(p, cx))
                });
            if let Some(was) = part_was(st.was.as_deref(), &st.value, k) {
                let undo = this.clone();
                row = row.changed(was).on_undo(move |window, cx| undo.update(cx, |e, cx| e.undo_part(p, k, window, cx)));
            } else if let Some(parent) = st.parent.as_deref().filter(|parent| part_of(parent, k) != value) {
                let up = this.clone();
                row = row
                    .parent_value(part_of(parent, k))
                    .on_use_parent(move |window, cx| up.update(cx, |e, cx| e.use_parent_part(p, k, window, cx)));
            }
            rows = rows.child(row);
        }
        Some(rows.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ap_gdf::PropertyKind;

    fn defs() -> Vec<PropertyDef> {
        ["Stiffness", "Return speed", "Return curve"]
            .iter()
            .map(|l| PropertyDef::new(&l.to_lowercase().replace(' ', "_"), l, "S", PropertyKind::Number, ""))
            .collect()
    }

    #[test]
    fn ap_prop_73_a_part_label_loses_the_deffiles_bracket_padding() {
        // xmodel.awi's cullOutDiameter and LODBiasPercent labels, as the deffile reader cleans their spaces.
        assert_eq!(clean_part_label("[ Detail ]"), "Detail");
        assert_eq!(clean_part_label("[ Performance ]"), "Performance");
        assert_eq!(clean_part_label("    [ Performance ]"), "Performance");
        assert_eq!(clean_part_label("[Performance]"), "Performance");
        assert_eq!(clean_part_label("Multipliers: [ Detail ]"), "Multipliers: Detail");
        assert_eq!(clean_part_label("Offsets: [ Detail ]"), "Offsets: Detail");
        // Anything else stays as written.
        for raw in ["Base Value", "(Multiply)", "X", "a [b] c", "[ ]", "[]", "[a] b]", "Detail ]"] {
            assert_eq!(clean_part_label(raw), raw, "{raw:?}");
        }
    }

    #[test]
    fn ap_prop_73_a_vector_parts_name_uses_the_clean_label() {
        let mut d = PropertyDef::new("cullOutOffsetCP", "Cull Out Diameter [ Performance ]", "S", PropertyKind::Number, "");
        d.vector_part = Some("[ Performance ]".into());
        assert_eq!(part_name(&d), "Cull Out Diameter Performance");
        d.label = "Cull Out Diameter Multipliers: [ Detail ]".into();
        d.vector_part = Some("Multipliers: [ Detail ]".into());
        assert_eq!(part_name(&d), "Cull Out Diameter Multipliers: Detail");
        let plain = PropertyDef::new("damage", "Damage", "S", PropertyKind::Number, "");
        assert_eq!(part_name(&plain), "Damage");
    }

    #[test]
    fn a_ranges_ends_are_named_minimum_and_maximum_not_x_and_y() {
        let mut d = PropertyDef::new("glossRangeMin", "Gloss Range X", "Specular", PropertyKind::Number, "");
        d.vector_key = Some("glossRangeMin".into());
        d.vector_part = Some("X".into());
        assert_eq!(part_name(&d), "Gloss Range minimum");
        d.key = "glossRangeMax".into();
        d.label = "Y".into();
        d.vector_part = Some("Y".into());
        assert_eq!(part_name(&d), "Maximum");
    }

    #[test]
    fn ap_prop_24_a_part_is_a_row_of_the_form_height() {
        assert!((row_height(5) - 192.).abs() < 0.01);
        assert!((row_height(0) - 32.).abs() < 0.01);
    }

    #[test]
    fn ap_prop_24_arrows_walk_the_parts_then_fall_through_at_the_ends() {
        assert_eq!(walk(0, 3, true), Some(1));
        assert_eq!(walk(1, 3, false), Some(0));
        assert_eq!(walk(2, 3, true), None, "↓ on the last part goes to the next row");
        assert_eq!(walk(0, 3, false), None, "↑ on the first part goes to the row above");
    }

    #[test]
    fn ap_prop_24_a_part_edit_writes_that_part_alone() {
        let d = defs();
        assert_eq!(plan("1, 2 ,3", 1, "5", &d, "Spring"), Fill::Value("1,5,3".to_owned()));
        assert_eq!(plan("1,2,3", 1, "2", &d, "Spring"), Fill::Value("1,2,3".to_owned()), "unchanged keeps the bytes");
    }

    #[test]
    fn ap_prop_24_a_comma_list_fills_the_parts_as_one_value() {
        let d = defs();
        assert_eq!(plan("", 2, "1, 2, 3", &d, "Spring"), Fill::Value("1,2,3".to_owned()), "a whole value lands from the first part");
        assert_eq!(plan("9,9,9", 1, "4,5", &d, "Spring"), Fill::Value("9,4,5".to_owned()), "a shorter run fills on from the part");
        assert_eq!(
            plan("", 0, "1,2,3,4", &d, "Spring"),
            Fill::Refused("That's 4 values; Spring has 3 parts.".to_owned())
        );
        assert_eq!(
            plan("", 2, "1,2", &d, "Spring"),
            Fill::Refused("That's 2 values; only 1 parts from Return curve on.".to_owned())
        );
    }

    #[test]
    fn ap_prop_24_a_parts_mark_follows_its_own_part() {
        assert_eq!(part_was(Some("1,2,3"), "1,5,3", 1).as_deref(), Some("2"));
        assert_eq!(part_was(Some("1,2,3"), "1,5,3", 0), None);
        assert_eq!(part_was(None, "1,5,3", 1), None);
        assert_eq!(part_of("1,2", 2), "", "a value that stops short shows an empty part");
    }
}
