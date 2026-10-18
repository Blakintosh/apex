//! Value editors outside the asset form: table mode's cells and its bulk editor, and a record table's cells. Each is
//! the form's own editor for the kind (scrub number, switch, dropdown, reference, text), made the first time its cell
//! is drawn. They never write a value: what the user did comes back as a [`CellOutcome`] for the view to write
//! through the store, so undo, validation and the journal are the form's.

use std::cell::RefCell;
use std::rc::Rc;

use ap_gdf::{PropertyDef, PropertyFileKind, PropertyKind, PropertyTextEditor};
use ap_model::lines::{self, LineShape};
use titanium::actions::{FocusHandle, Focusable as _};
use titanium::prelude::*;

use crate::document::Document;
use crate::editor::{form, number, values, widgets};

/// Which editor a value gets. Colours, files and line lists are edited as their text here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellKind {
    Number,
    Toggle,
    Choice,
    Ref,
    Text,
    /// "r g b a" with a swatch.
    Color,
    File,
    /// A file name or bone offered as the user types.
    Suggest,
}

pub fn kind_of(def: &PropertyDef) -> CellKind {
    match def.kind {
        PropertyKind::Number => CellKind::Number,
        PropertyKind::Toggle => CellKind::Toggle,
        PropertyKind::Choice => CellKind::Choice,
        PropertyKind::AssetRef => CellKind::Ref,
        PropertyKind::Text if def.file_kind != PropertyFileKind::None => CellKind::File,
        PropertyKind::Text if def.text_editor == PropertyTextEditor::Color => CellKind::Color,
        PropertyKind::Text if matches!(def.text_editor, PropertyTextEditor::FileList | PropertyTextEditor::Bone) => {
            CellKind::Suggest
        }
        PropertyKind::Text => CellKind::Text,
    }
}

/// What a colour cell edits against: the value it last showed (an edit rewrites part of it).
type Held = Rc<RefCell<String>>;

/// A cell's editor.
pub enum Cell {
    Number(Entity<ScrubNumber>),
    /// The options' stored values, in the order the field lists them (they change with the value).
    Choice(Entity<ChoiceField>, Rc<RefCell<Vec<String>>>),
    Ref(Entity<RefField>),
    Text(Entity<TextInput>),
    Color(Entity<ColorSwatch>, Held),
    File(Entity<PathField>),
    Suggest(Entity<SuggestField>),
    /// A checkbox or switch, drawn fresh each frame; the handle is where the keyboard goes.
    Toggle(FocusHandle),
    /// A line list (hideTags, materials, skinOverride): a one-line summary opening the list in a popup (AP-LINE-10).
    /// The value it was last synced to is kept for composing the next one.
    Lines(Entity<LineSummary>, Rc<RefCell<String>>),
}

/// What a cell offers beyond its own text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    /// The files of a folder.
    Files,
    /// The bones of the row's model.
    Bones,
    /// The surfaces of the row's model file.
    Surfaces,
}

/// What `def`'s cell suggests, if anything (AP-PROP-19, -59).
pub fn offer_of(def: &PropertyDef) -> Option<Offer> {
    if widgets::kind_of(def) == widgets::FieldKind::Lines {
        return match lines::shape_of(def) {
            LineShape::Bone => Some(Offer::Bones),
            LineShape::SkinOverride => Some(Offer::Surfaces),
            _ => None,
        };
    }
    match widgets::kind_of(def) {
        widgets::FieldKind::FileList => Some(Offer::Files),
        widgets::FieldKind::Bone => Some(Offer::Bones),
        _ => None,
    }
}

/// What a cell on asset `id` is offered, and what the list is made from (to ask again when that moves): as the C#
/// table does, a bone or surface is read from the model the row's own keys name (a table cell has no inherited
/// values); a file list needs no row.
pub fn model_source(def: &PropertyDef, document: &Document, id: ap_model::record::RecordId) -> Option<(Option<SuggestSource>, bool, String)> {
    use crate::editor::slots;
    let offer = offer_of(def)?;
    let Some(root) = document.root.clone() else { return Some((None, false, String::new())) };
    let store = &document.store;
    let own = |key: &str| store.value(id, key).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    let from = |path: &Option<std::path::PathBuf>| path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
    Some(match offer {
        Offer::Files => (Some(slots::files_suggest(root, def)), true, String::new()),
        Offer::Bones => {
            let path = slots::bone_model_file(store, &own, def, &root);
            (Some(slots::bones_suggest(path.clone())), true, from(&path))
        }
        Offer::Surfaces => {
            let path = own("filename").and_then(|f| ap_files::field_files::model_file(&f, &root));
            (Some(slots::surfaces_suggest(path.clone())), true, from(&path))
        }
    })
}

/// A number cell takes a typed comma list as typed (a part of a value in parts fills its siblings from it).
pub fn allow_list_paste(cell: &Cell, cx: &mut App) {
    if let Cell::Number(f) = cell {
        f.update(cx, |f, _| f.set_list_paste(true));
    }
}

/// Gives a cell the list it offers (`model_source`).
pub fn set_model_source(cell: &Cell, source: Option<SuggestSource>, available: bool, cx: &mut App) {
    match cell {
        Cell::Suggest(f) => f.update(cx, |f, cx| f.set_source(source, available, cx)),
        Cell::Lines(summary, _) => {
            let editor = summary.read(cx).editor().clone();
            editor.update(cx, |e, cx| e.set_suggest_source(0, source, available, cx));
        }
        _ => {}
    }
}

/// What the user did in a cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CellOutcome {
    /// Write this value; `continuous` for a scrub tick or an arrow step (undo merges a run of them).
    Write { value: String, continuous: bool },
    /// Show the stored value again (a cancelled or unchanged edit).
    Resync,
    /// Follow a reference to its asset.
    Follow(String),
    /// A line for the status bar ("‘x’ is not a number").
    Status(String),
    /// A number cell was given text that isn't a number: a host that fills parts from a comma list takes it; any other
    /// says "‘x’ is not a number".
    List(String),
}

/// A choice's options for `value`: the definition's, with the value added when it isn't one (AP-PROP-49).
fn choice_items(def: &PropertyDef, value: &str) -> (Vec<ChoiceOption>, Vec<String>, Option<usize>) {
    let state = form::PropState { value: value.to_owned(), ..Default::default() };
    let (mut opts, mut at) = form::choice_options(def, &state);
    // A cell draws a value that isn't in the list as blank, as the C# table does (AP-PROP-31).
    if at.is_some_and(|i| i + 1 == opts.len()) && opts.len() > def.choices.len() {
        opts.pop();
        at = None;
    }
    let values = opts.iter().map(|(v, _)| v.clone()).collect();
    let options =
        opts.into_iter().map(|(v, l)| if v == l { ChoiceOption::new(v) } else { ChoiceOption::labelled(v, l) }).collect();
    (options, values, at)
}

/// Makes the editor for `def` showing `value`. Its events come to `on` on the view that owns it, which keeps the
/// returned subscription as long as the cell.
#[allow(clippy::too_many_lines, reason = "one arm per kind of editor")]
pub fn make<T: 'static>(
    def: &PropertyDef,
    value: &str,
    document: &Entity<Document>,
    window: &mut Window,
    cx: &mut Context<T>,
    on: impl Fn(&mut T, CellOutcome, &mut Window, &mut Context<T>) + 'static,
) -> (Cell, Option<Subscription>) {
    if widgets::kind_of(def) == widgets::FieldKind::Lines {
        return make_lines(def, value, document, window, cx, on);
    }
    match kind_of(def) {
        CellKind::Toggle => (Cell::Toggle(cx.focus_handle().tab_index(0).tab_stop(true)), None),
        CellKind::Number => {
            let field = cx.new(|cx| {
                let mut f = ScrubNumber::new(def.label.clone(), value.to_owned(), window, cx);
                f.set_integer(def.is_integer);
                f
            });
            if def.has_range() {
                let range = form::number_range_hint(def).unwrap_or_default();
                field.update(cx, |f, cx| f.set_range(Some(range.into()), cx));
            }
            let (step, integer) = (number::step_of(def), def.is_integer);
            let sub = cx.subscribe_in(&field, window, move |this: &mut T, field, event: &ScrubEvent, window, cx| {
                let current = field.read(cx).value().to_string();
                let outcome = match event {
                    ScrubEvent::Step { steps, continuous } => match number::stepped(&current, step, integer, *steps) {
                        Some(next) => CellOutcome::Write { value: next, continuous: *continuous },
                        None => return,
                    },
                    ScrubEvent::Commit(text) => match number::committed(&current, text) {
                        Ok(Some(next)) => CellOutcome::Write { value: next, continuous: false },
                        Ok(None) => CellOutcome::Resync,
                        Err(()) => CellOutcome::List(text.to_string()),
                    },
                    ScrubEvent::Cancel => CellOutcome::Resync,
                };
                on(this, outcome, window, cx);
            });
            (Cell::Number(field), Some(sub))
        }
        CellKind::Choice => {
            let (options, values, at) = choice_items(def, value);
            let values = Rc::new(RefCell::new(values));
            let field = cx.new(|cx| ChoiceField::new(def.label.clone(), options, at, window, cx));
            // An empty optional field shows what empty means (AP-TBL-54).
            if !def.default.is_empty() {
                field.update(cx, |f, cx| f.set_unlisted(def.default.clone(), cx));
            }
            let held = values.clone();
            let sub = cx.subscribe_in(&field, window, move |this: &mut T, _, ChoiceEvent::Pick(k), window, cx| {
                let picked = held.borrow().get(*k).cloned();
                if let Some(value) = picked {
                    on(this, CellOutcome::Write { value, continuous: false }, window, cx);
                }
            });
            (Cell::Choice(field, values), Some(sub))
        }
        CellKind::Ref => {
            let doc = document.clone();
            let ref_type = def.ref_type.clone();
            let source: RefSource =
                Rc::new(move |q, _, cx| Task::ready(widgets::suggestions(&doc.read(cx).store, &ref_type, &q)));
            let field = cx.new(|cx| {
                RefField::new(
                    def.label.clone(),
                    widgets::kind_dot(&def.ref_type),
                    def.ref_type.clone(),
                    value.to_owned(),
                    source,
                    window,
                    cx,
                )
            });
            let sub = cx.subscribe_in(&field, window, move |this: &mut T, _, event: &RefEvent, window, cx| {
                let outcome = match event {
                    RefEvent::Commit(name) => CellOutcome::Write { value: name.to_string(), continuous: false },
                    RefEvent::Follow(name) => CellOutcome::Follow(name.to_string()),
                };
                on(this, outcome, window, cx);
            });
            (Cell::Ref(field), Some(sub))
        }
        CellKind::Color => {
            let alpha = def.show_alpha;
            let held: Held = Rc::new(RefCell::new(value.to_owned()));
            let swatch = cx.new(|cx| ColorSwatch::new(def.label.clone(), values::color_rgba(value), alpha, window, cx));
            let current = held.clone();
            let sub = cx.subscribe_in(
                &swatch,
                window,
                move |this: &mut T, swatch, ColorEvent::Change { rgba, continuous }, window, cx| {
                    let next = values::color_write(&current.borrow(), *rgba, alpha, swatch.read(cx).from_hex());
                    if next != *current.borrow() {
                        on(this, CellOutcome::Write { value: next, continuous: *continuous }, window, cx);
                    }
                },
            );
            (Cell::Color(swatch, held), Some(sub))
        }
        CellKind::File => {
            let field = cx.new(|cx| {
                let mut f = PathField::new(def.label.clone(), value.to_owned(), def.default.clone(), window, cx);
                f.set_browse(Browse::Disabled("Open the asset to browse for a file.".into()), cx);
                f
            });
            let sub = cx.subscribe_in(&field, window, move |this: &mut T, _, event: &PathEvent, window, cx| {
                let outcome = match event {
                    PathEvent::Commit(text) => CellOutcome::Write { value: text.to_string(), continuous: false },
                    PathEvent::Browse => CellOutcome::Status("Open the asset to browse for a file.".into()),
                };
                on(this, outcome, window, cx);
            });
            (Cell::File(field), Some(sub))
        }
        CellKind::Suggest => {
            let field = cx.new(|cx| SuggestField::new(def.label.clone(), value.to_owned(), def.default.clone(), window, cx));
            let sub = cx.subscribe_in(&field, window, move |this: &mut T, _, SuggestEvent::Commit(text), window, cx| {
                on(this, CellOutcome::Write { value: text.to_string(), continuous: false }, window, cx);
            });
            (Cell::Suggest(field), Some(sub))
        }
        CellKind::Text => {
            let input = cx.new(|cx| {
                let mut input = text_input(def.default.clone(), window, cx);
                input.set_value(value.to_owned(), window, cx);
                input
            });
            let sub = cx.subscribe_in(&input, window, move |this: &mut T, input, event: &TextInputEvent, window, cx| {
                if matches!(event, TextInputEvent::PressEnter { secondary: false, .. } | TextInputEvent::Blur) {
                    let typed = input.read(cx).value().to_string();
                    on(this, CellOutcome::Write { value: typed, continuous: false }, window, cx);
                    if matches!(event, TextInputEvent::PressEnter { .. }) {
                        input.update(cx, |input, cx| input.select_all(window, cx));
                    }
                }
            });
            (Cell::Text(input), Some(sub))
        }
    }
}

/// A line list's cell: the summary button and, in its popup, the list (material suggestions, tag and surface pairs).
/// Tags and surfaces are offered once the host gives the cell the row's model (`set_model_source`).
fn make_lines<T: 'static>(
    def: &PropertyDef,
    value: &str,
    document: &Entity<Document>,
    window: &mut Window,
    cx: &mut Context<T>,
    on: impl Fn(&mut T, CellOutcome, &mut Window, &mut Context<T>) + 'static,
) -> (Cell, Option<Subscription>) {
    let shape = lines::shape_of(def);
    let label = SharedString::from(def.label.clone());
    let items = widgets::line_items(value, shape);
    let editor = cx.new(|cx| widgets::new_line_list(label, shape, items, window, cx));
    // The tag and surface columns suggest once the cell is given a model to read (`set_model_source`).
    let suggest = matches!(shape, LineShape::Bone | LineShape::SkinOverride)
        .then_some(ItemEditor::Suggest { source: None, available: false });
    let (bones, surfaces) = if shape == LineShape::Bone { (suggest, None) } else { (None, suggest) };
    let editors = widgets::item_editors(shape, document, bones, surfaces);
    editor.update(cx, |e, cx| e.set_editors(editors, window, cx));
    let summary = cx.new(|cx| LineSummary::new(editor.clone(), shape == LineShape::SkinOverride, window, cx));
    let held = Rc::new(RefCell::new(value.to_owned()));
    let on = Rc::new(on);
    let (changed, previous) = (on.clone(), held.clone());
    let change = cx.subscribe_in(&editor, window, move |this: &mut T, _, LineListEvent::Change(items), window, cx| {
        let next = widgets::lines_value(items, &previous.borrow(), shape);
        changed(this, CellOutcome::Write { value: next, continuous: false }, window, cx);
    });
    let open = cx.subscribe_in(&editor, window, move |this: &mut T, _, LineListOpen(name), window, cx| {
        on(this, CellOutcome::Follow(name.to_string()), window, cx);
    });
    (Cell::Lines(summary, held), Some(Subscription::join(change, open)))
}

/// A line list summary's text and tooltip: "3 tags", and the items one per line (AP-LINE-09).
fn lines_summary(value: &str, shape: LineShape) -> (String, String) {
    let items = lines::items(value);
    let text = lines::summary(shape, items.len());
    let tip = if items.is_empty() { text.clone() } else { items.join("\n") };
    (text, tip)
}

/// How a cell shows: its value, dimmed when inherited, and whether it can be edited.
#[derive(Clone, Debug, Default)]
pub struct Look {
    pub inherited: bool,
    pub disabled: Option<SharedString>,
    pub can_follow: bool,
    /// A toggle is drawn as a small switch rather than a checkbox (a record table's cells).
    pub switch: bool,
    /// The accessible name of a text editor (the table names its text cells by column).
    pub name: Option<SharedString>,
}

/// Brings a cell's editor to `value`. Typing in progress in a text cell is left alone.
pub fn sync(cell: &Cell, def: &PropertyDef, value: &str, look: &Look, window: &mut Window, cx: &mut App) {
    match cell {
        Cell::Number(f) => f.update(cx, |f, cx| {
            if f.value() != value {
                f.set_value(value.to_owned(), window, cx);
            }
            f.set_disabled(look.disabled.clone(), window, cx);
            f.set_inherited(look.inherited, cx);
        }),
        Cell::Choice(f, held) => {
            let (options, values, at) = choice_items(def, value);
            *held.borrow_mut() = values;
            f.update(cx, |f, cx| {
                f.set_options(options, at, cx);
                f.set_disabled(look.disabled.clone(), cx);
                f.set_inherited(look.inherited, cx);
            });
        }
        Cell::Ref(f) => f.update(cx, |f, cx| {
            if f.value() != value {
                f.set_value(value.to_owned(), window, cx);
            }
            f.set_can_follow(look.can_follow, cx);
            f.set_disabled(look.disabled.clone(), cx);
            f.set_inherited(look.inherited, cx);
        }),
        Cell::Text(input) => {
            let focused = input.read(cx).focus_handle(cx).is_focused(window);
            if !focused && input.read(cx).value() != value {
                input.update(cx, |input, cx| input.set_value(value.to_owned(), window, cx));
            }
        }
        Cell::Color(f, held) => {
            *held.borrow_mut() = value.to_owned();
            f.update(cx, |f, cx| {
                f.set_rgba(values::color_rgba(value), window, cx);
                f.set_disabled(look.disabled.clone(), cx);
            });
        }
        Cell::File(f) => f.update(cx, |f, cx| {
            if f.value().as_ref() != value {
                f.set_value(value.to_owned(), window, cx);
            }
            f.set_inherited(look.inherited, cx);
        }),
        Cell::Suggest(f) => f.update(cx, |f, cx| {
            if f.value().as_ref() != value {
                f.set_value(value.to_owned(), window, cx);
            }
            f.set_disabled(look.disabled.clone(), cx);
            f.set_inherited(look.inherited, cx);
        }),
        Cell::Toggle(_) => {}
        Cell::Lines(summary, held) => {
            *held.borrow_mut() = value.to_owned();
            let shape = lines::shape_of(def);
            let items = widgets::line_items(value, shape);
            let (text, tip) = lines_summary(value, shape);
            summary.update(cx, |s, cx| {
                s.editor().clone().update(cx, |e, cx| {
                    if e.items() != items {
                        e.set_items(items, window, cx);
                    }
                    e.revalidate(cx);
                });
                s.set_summary(text, tip, cx);
                s.set_inherited(look.inherited, cx);
                s.set_disabled(look.disabled.clone(), window, cx);
            });
        }
    }
}

/// The cell's element. A switch is drawn here, mono On/Off, and reports a flip to `on_toggle`.
pub fn element(
    cell: &Cell,
    id: (&'static str, usize),
    value: &str,
    look: &Look,
    on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    match cell {
        Cell::Number(f) => f.clone().into_any_element(),
        Cell::Choice(f, _) => f.clone().into_any_element(),
        Cell::Ref(f) => f.clone().into_any_element(),
        Cell::Text(input) => match &look.name {
            Some(name) => TextField::new(input).mono().accessible_name(name.clone()).into_any_element(),
            None => TextField::new(input).mono().into_any_element(),
        },
        Cell::Lines(summary, _) => summary.clone().into_any_element(),
        Cell::Color(swatch, _) => hstack()
            .gap(Space::S2)
            .align(Align::Center)
            .child(swatch.clone())
            .child(text(Text::MonoSmall, value.to_owned()).fg(Fg::Muted).truncate())
            .into_any_element(),
        Cell::File(f) => f.clone().into_any_element(),
        Cell::Suggest(f) => f.clone().into_any_element(),
        Cell::Toggle(handle) => {
            let on = value == "1";
            let mut toggle = Checkbox::new(id, if on { "On" } else { "Off" }, on).mono().focus_handle(handle.clone());
            if look.switch {
                toggle = toggle.switch();
            }
            toggle = match &look.disabled {
                Some(reason) => toggle.disabled(reason.clone()),
                None => toggle.on_toggle(on_toggle),
            };
            toggle.into_any_element()
        }
    }
}

/// The keyboard target of a cell's editor.
pub fn focus_handle(cell: &Cell, cx: &App) -> Option<FocusHandle> {
    match cell {
        Cell::Number(f) => Some(f.read(cx).focus_handle(cx)),
        Cell::Choice(f, _) => Some(f.read(cx).focus_handle(cx)),
        Cell::Ref(f) => Some(f.read(cx).focus_handle(cx)),
        Cell::Text(f) => Some(f.read(cx).focus_handle(cx)),
        Cell::Lines(f, _) => Some(f.read(cx).focus_handle(cx)),
        Cell::Color(f, _) => Some(f.read(cx).focus_handle(cx)),
        Cell::File(f) => Some(f.read(cx).focus_handle(cx)),
        Cell::Suggest(f) => Some(f.read(cx).focus_handle(cx)),
        Cell::Toggle(handle) => Some(handle.clone()),
    }
}

/// Whether the keyboard is in the cell's editor (or a list it opened).
pub fn has_focus(cell: &Cell, window: &Window, cx: &App) -> bool {
    if let Cell::Lines(f, _) = cell {
        return f.read(cx).has_focus(window, cx);
    }
    focus_handle(cell, cx).is_some_and(|f| f.contains_focused(window, cx))
}

/// Throws away typing in progress (Ctrl+Z, Esc): true when there was some.
pub fn discard_typing(cell: &Cell, window: &mut Window, cx: &mut App) -> bool {
    match cell {
        Cell::Number(f) => f.update(cx, |f, cx| f.discard_typing(window, cx)),
        Cell::Ref(f) => f.update(cx, |f, cx| f.discard_typing(window, cx)),
        _ => false,
    }
}

/// Esc in a cell (AP-TBL-27): typing not yet committed is thrown away, and a text field goes back to `shown`, what the
/// cell last showed. True when there was some.
pub fn revert_typing(cell: &Cell, shown: Option<&str>, window: &mut Window, cx: &mut App) -> bool {
    if discard_typing(cell, window, cx) {
        return true;
    }
    if let (Cell::Text(input), Some(shown)) = (cell, shown)
        && input.read(cx).value() != shown
    {
        let shown = shown.to_owned();
        input.update(cx, |input, cx| input.set_value(shown, window, cx));
        return true;
    }
    false
}

/// Whether the cell's text field has text selected (Ctrl+C then copies the text, not rows).
pub fn has_selection(cell: &Cell, cx: &App) -> bool {
    match cell {
        Cell::Text(input) => !input.read(cx).selected_range().is_empty(),
        _ => false,
    }
}

/// What typing in a cell commits as: a number must read as one.
pub fn committed_text(kind: CellKind, stored: &str, typed: &str) -> Option<String> {
    match kind {
        CellKind::Number => number::committed(stored, typed).ok().flatten(),
        _ => Some(typed.to_owned()),
    }
}

/// What is typed in the cell and not yet committed, when it differs from the stored `value` (Ctrl+Enter commits it
/// before adding a row, AP-TBL-42).
pub fn pending_edit(cell: &Cell, value: &str, cx: &App) -> Option<String> {
    match cell {
        Cell::Number(f) => f.read(cx).typed_text(cx),
        Cell::Ref(f) => f.read(cx).typed_text(cx),
        Cell::Text(input) => {
            let typed = input.read(cx).value().to_string();
            (typed != value).then_some(typed)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_line_09_a_cell_reads_the_count_and_its_tooltip_lists_the_items() {
        assert_eq!(lines_summary("", LineShape::Bone), ("No tags".to_owned(), "No tags".to_owned()));
        let (text, tip) = lines_summary("tag_a\\r\\ntag_b\\r\\ntag_c", LineShape::Bone);
        assert_eq!(text, "3 tags");
        assert_eq!(tip, "tag_a\ntag_b\ntag_c");
        assert_eq!(lines_summary("mtl_a nodraw", LineShape::SkinOverride).0, "1 override");
        assert_eq!(lines_summary("mtl_a", LineShape::Material).0, "1 material");
    }

    use ap_gdf::{PropertyDef, PropertyFileKind, PropertyKind, PropertyTextEditor};

    fn text(editor: PropertyTextEditor, file: PropertyFileKind) -> PropertyDef {
        let mut def = PropertyDef::new("k", "K", "General", PropertyKind::Text, "");
        def.text_editor = editor;
        def.file_kind = file;
        def
    }

    #[test]
    fn ap_tbl_23_each_kind_of_value_gets_the_editor_the_form_gives_it() {
        let none = PropertyFileKind::None;
        assert_eq!(kind_of(&text(PropertyTextEditor::Plain, none)), CellKind::Text);
        assert_eq!(kind_of(&text(PropertyTextEditor::Color, none)), CellKind::Color);
        assert_eq!(kind_of(&text(PropertyTextEditor::FileList, none)), CellKind::Suggest);
        assert_eq!(kind_of(&text(PropertyTextEditor::Bone, none)), CellKind::Suggest);
        assert_eq!(kind_of(&text(PropertyTextEditor::Plain, PropertyFileKind::Texture)), CellKind::File);
        assert_eq!(kind_of(&PropertyDef::new("k", "K", "G", PropertyKind::Toggle, "")), CellKind::Toggle);
    }

    #[test]
    fn ap_tbl_23_the_form_and_the_cell_agree_on_the_kind() {
        use crate::editor::widgets::{FieldKind, kind_of as form_kind};
        for editor in [PropertyTextEditor::Plain, PropertyTextEditor::Color, PropertyTextEditor::FileList, PropertyTextEditor::Bone] {
            for file in [PropertyFileKind::None, PropertyFileKind::Model] {
                let def = text(editor, file);
                let expect = match form_kind(&def) {
                    FieldKind::File => CellKind::File,
                    FieldKind::Color => CellKind::Color,
                    FieldKind::FileList | FieldKind::Bone => CellKind::Suggest,
                    FieldKind::Lines => continue,
                    _ => CellKind::Text,
                };
                assert_eq!(kind_of(&def), expect, "{editor:?} {file:?}");
            }
        }
    }

    #[test]
    fn ap_tbl_27_a_number_must_read_as_one_to_be_committed_text_is_taken_as_typed() {
        assert_eq!(committed_text(CellKind::Number, "1", "x"), None);
        assert_eq!(committed_text(CellKind::Number, "1", " 2.5 ").as_deref(), Some("2.5"));
        assert_eq!(committed_text(CellKind::Text, "a", "ab").as_deref(), Some("ab"));
    }
}
