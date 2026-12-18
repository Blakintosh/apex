//! The value editors of the form (AP-PROP-01): one per property, made the first time its row is drawn and kept while
//! the tab is open. They never write a value themselves; their events come here, and every edit goes through
//! `AssetEditor::write` (the store, undo, the problem index).

use std::rc::Rc;

use ap_gdf::{PropertyDef, PropertyKind, PropertyTextEditor};
use ap_model::lines::{self, LineShape};
use ap_model::query;
use titanium::actions::{FocusHandle, Focusable as _};
use titanium::prelude::*;

use super::form::{self, PropState};
use super::{AssetEditor, EditorEvent, files, number, values};
use crate::guard::GuardedSpawn as _;

/// Which editor a property gets, by its schema (AP-PROP-01, in the view model's order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Number,
    Toggle,
    Choice,
    Ref,
    Lines,
    File,
    Color,
    /// A file name picked from the files in a folder (AP-PROP-19).
    FileList,
    /// A bone of the asset's model (AP-PROP-19).
    Bone,
    Text,
}

pub fn kind_of(def: &PropertyDef) -> FieldKind {
    match def.kind {
        PropertyKind::Number => FieldKind::Number,
        PropertyKind::Toggle => FieldKind::Toggle,
        PropertyKind::Choice => FieldKind::Choice,
        PropertyKind::AssetRef => FieldKind::Ref,
        PropertyKind::Text if def.text_editor == PropertyTextEditor::Lines => FieldKind::Lines,
        PropertyKind::Text if def.file_kind != ap_gdf::PropertyFileKind::None => FieldKind::File,
        PropertyKind::Text if def.text_editor == PropertyTextEditor::Color => FieldKind::Color,
        PropertyKind::Text if def.text_editor == PropertyTextEditor::FileList => FieldKind::FileList,
        PropertyKind::Text if def.text_editor == PropertyTextEditor::Bone => FieldKind::Bone,
        PropertyKind::Text => FieldKind::Text,
    }
}

/// A property's editor.
#[derive(Clone)]
pub enum Widget {
    Number(Entity<ScrubNumber>),
    /// The options' stored values, in the order the field lists them.
    Choice(Entity<ChoiceField>, Vec<String>),
    Ref(Entity<RefField>),
    Text(Entity<TextInput>),
    File(Entity<PathField>),
    /// A file-list or bone field: a text field offering values.
    Suggest(Entity<SuggestField>),
    Color(Entity<ColorSwatch>),
    Lines(Entity<LineListEditor>, LineShape),
    /// A skinOverride list laid out by the model's surfaces (AP-PROP-21).
    Slots(Entity<SlotList>),
    /// A checkbox, drawn fresh each frame; the handle lets a Tab into it select its row (AP-EDT-24).
    Toggle(FocusHandle),
}

/// The Asset kind's dot for a reference field: the type's family, or none (a grey dot) for a type without one.
pub(crate) fn kind_dot(type_name: &str) -> Option<Kind> {
    crate::explorer::kind_of(type_name)
}

/// A line list's items as the editor lists them: lines, or skinOverride's pairs.
pub(crate) fn line_items(value: &str, shape: LineShape) -> Vec<LineItem> {
    lines::items(value)
        .into_iter()
        .map(|line| {
            if shape == LineShape::SkinOverride {
                let (surface, replacement) = lines::split_pair(line);
                LineItem::pair(surface.to_owned(), replacement.to_owned())
            } else {
                LineItem::line(line.to_owned())
            }
        })
        .collect()
}

/// What the editor says about a material item's name (AP-LINE-08): a material neither in the index nor shipped with the
/// game is a problem, `nodraw` never is, and a loaded one can be opened.
pub(crate) fn material_check(doc: &crate::document::Document, name: &str) -> ItemCheck {
    if name.eq_ignore_ascii_case(lines::NO_DRAW) {
        return ItemCheck::default();
    }
    let exists = super::ref_exists(&doc.store, "material", name) || doc.shipped.contains("material", name);
    ItemCheck {
        problem: (!exists).then(|| SharedString::from(format!("No material named ‘{name}’"))),
        can_open: doc.store.find_typed("material", name).is_some(),
    }
}

/// A material column: material suggestions, the type's dot, a ⚠ for a name that isn't one (AP-LINE-03).
pub(crate) fn material_editor(document: &Entity<crate::document::Document>) -> ItemEditor {
    let suggest = document.clone();
    let source: RefSource = Rc::new(move |q, _, cx| Task::ready(suggestions(&suggest.read(cx).store, "material", &q)));
    let doc = document.clone();
    let check: ItemChecker = Rc::new(move |name, cx| material_check(doc.read(cx), name));
    ItemEditor::Reference { kind: kind_dot("material"), type_name: "material".into(), source, check }
}

/// The list's editors per column for `shape`, except the suggest columns' sources (`bones`, `surfaces`), which need
/// the asset's model.
pub(crate) fn item_editors(
    shape: LineShape,
    document: &Entity<crate::document::Document>,
    bones: Option<ItemEditor>,
    surfaces: Option<ItemEditor>,
) -> Vec<ItemEditor> {
    match shape {
        LineShape::Material => vec![material_editor(document)],
        LineShape::SkinOverride => vec![surfaces.unwrap_or(ItemEditor::Text), material_editor(document)],
        LineShape::Bone => vec![bones.unwrap_or(ItemEditor::Text)],
        LineShape::Plain => vec![ItemEditor::Text],
    }
}

/// A line list for `shape` (AP-LINE-03): the placeholders and column titles the shape reads.
pub(crate) fn new_line_list(
    label: SharedString,
    shape: LineShape,
    items: Vec<LineItem>,
    window: &mut Window,
    cx: &mut Context<LineListEditor>,
) -> LineListEditor {
    match shape {
        LineShape::SkinOverride => LineListEditor::pairs(
            label,
            ["Surface material".into(), "Override".into()],
            ["Surface material".into(), "Replacement".into()],
            items,
            window,
            cx,
        ),
        LineShape::Material => LineListEditor::lines(label, "Add a material", items, window, cx),
        LineShape::Bone => LineListEditor::lines(label, "Add a tag", items, window, cx),
        LineShape::Plain => LineListEditor::lines(label, "Add a line", items, window, cx),
    }
}

/// The value after a line list changed: its items as lines, in the value's own shape.
pub(crate) fn lines_value(items: &[LineItem], previous: &str, shape: LineShape) -> String {
    let lines: Vec<String> = items
        .iter()
        .map(|item| match &item.second {
            Some(second) => lines::join_pair(&item.text, second),
            None => item.text.trim().to_owned(),
        })
        .filter(|l| !l.is_empty())
        .collect();
    lines::compose(&lines, previous, shape)
}

impl AssetEditor {
    /// Property `i`'s editor, made now if it hasn't been.
    pub(super) fn ensure_widget(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.ensure_parts(i, window, cx) || self.widgets.contains_key(&i) {
            return;
        }
        let Some(prop) = self.form.props.get(i) else { return };
        let def = prop.def.clone();
        let st = self.states[i].clone();
        let widget = match kind_of(&def) {
            FieldKind::Number => self.make_number(i, &def, &st, window, cx),
            FieldKind::Toggle => Widget::Toggle(cx.focus_handle()),
            FieldKind::Choice => self.make_choice(i, &def, &st, window, cx),
            FieldKind::Ref => self.make_ref(i, &def, &st, window, cx),
            FieldKind::Lines => self.make_lines(i, &def, &st, window, cx),
            FieldKind::File => self.make_file(i, &def, &st, window, cx),
            FieldKind::Color => self.make_color(i, &def, &st, window, cx),
            FieldKind::FileList | FieldKind::Bone => self.make_suggest(i, &def, &st, window, cx),
            FieldKind::Text => Widget::Text(self.make_text(i, &def, &st, window, cx)),
        };
        self.widgets.insert(i, widget);
        self.sync_widget(i, window, cx);
    }

    fn make_number(
        &mut self,
        i: usize,
        def: &PropertyDef,
        st: &PropState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Widget {
        let field = cx.new(|cx| {
            let mut f = ScrubNumber::new(super::parts::part_name(def), st.value.clone(), window, cx);
            f.set_integer(def.is_integer);
            f
        });
        if let Some(range) = form::number_range_hint(def) {
            field.update(cx, |f, cx| f.set_range(Some(range.into()), cx));
        }
        if def.has_range() {
            field.update(cx, |f, cx| f.set_bounds(Some(def.min), Some(def.max), cx));
        }
        // A range's end (bounds.rs) steps in decimals and never passes the other end.
        let pair = super::bounds::pair_of(&self.form, i);
        let step = if pair.is_some() { super::bounds::step(def) } else { number::step_of(def) };
        let integer = def.is_integer;
        let sub = cx.subscribe_in(&field, window, move |this: &mut Self, _, event: &ScrubEvent, window, cx| {
            let value = this.states[i].value.clone();
            let other = pair.map(|(bound, o)| (bound, this.states.get(o).map(|s| s.value.clone()).unwrap_or_default()));
            match event {
                ScrubEvent::Step { steps, continuous } => {
                    let Some(next) = number::stepped(&value, step, integer, *steps) else { return };
                    let next = match &other {
                        Some((bound, other)) => {
                            let target = super::bounds::step_target(*bound, &value, next.clone(), other);
                            if target.as_deref() != Some(next.as_str()) {
                                cx.emit(EditorEvent::Status(super::bounds::stopped(*bound, other).into()));
                            }
                            match target {
                                Some(t) => t,
                                None => return this.sync_widget(i, window, cx),
                            }
                        }
                        None => next,
                    };
                    this.write(i, Some(next), *continuous, window, cx);
                }
                ScrubEvent::Commit(text) => match number::committed(&value, text) {
                    Ok(Some(next)) => match other.filter(|(bound, o)| super::bounds::would_invert(*bound, &next, o)) {
                        // An inverted range isn't written: the field shows the stored value again and the status says
                        // why and what to do instead.
                        Some((bound, o)) => {
                            this.sync_widget(i, window, cx);
                            cx.emit(EditorEvent::Status(super::bounds::refusal(bound, &next, &o).into()));
                        }
                        None => this.write(i, Some(next), false, window, cx),
                    },
                    Ok(None) => this.sync_widget(i, window, cx),
                    Err(()) => cx.emit(EditorEvent::Status(format!("‘{text}’ is not a number").into())),
                },
                ScrubEvent::Cancel => this.sync_widget(i, window, cx),
            }
        });
        self._subscriptions.push(sub);
        Widget::Number(field)
    }

    fn choice_items(def: &PropertyDef, st: &PropState) -> (Vec<ChoiceOption>, Vec<String>, Option<usize>) {
        let (opts, at) = form::choice_options(def, st);
        let values: Vec<String> = opts.iter().map(|(v, _)| v.clone()).collect();
        let options = opts
            .into_iter()
            .map(|(v, l)| if v == l { ChoiceOption::new(v) } else { ChoiceOption::labelled(v, l) })
            .collect();
        (options, values, at)
    }

    fn make_choice(
        &mut self,
        i: usize,
        def: &PropertyDef,
        st: &PropState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Widget {
        let (options, values, at) = Self::choice_items(def, st);
        let field = cx.new(|cx| ChoiceField::new(def.label.clone(), options, at, window, cx));
        let sub = cx.subscribe_in(&field, window, move |this: &mut Self, _, ChoiceEvent::Pick(k), window, cx| {
            let picked = match this.widgets.get(&i) {
                Some(Widget::Choice(_, values)) => picked_value(values, *k),
                _ => None,
            };
            if let Some(value) = picked {
                this.write(i, Some(value), false, window, cx);
            }
        });
        self._subscriptions.push(sub);
        Widget::Choice(field, values)
    }

    fn make_ref(
        &mut self,
        i: usize,
        def: &PropertyDef,
        st: &PropState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Widget {
        let document = self.document.clone();
        let ref_type = def.ref_type.clone();
        let source: RefSource =
            Rc::new(move |q, _, cx| Task::ready(suggestions(&document.read(cx).store, &ref_type, &q)));
        // An empty value shows the default it means as the placeholder (AP-PROP-38); an xanim's empty Model shows the
        // hands the preview draws instead (never written to the GDT).
        let hint = self.model_hint(i).map(|(hands, _)| hands);
        if let Some(ui) = &mut self.anim
            && def.key.eq_ignore_ascii_case("previewModel")
        {
            ui.shown_hint = hint.clone();
        }
        let placeholder = hint.unwrap_or_else(|| def.default.clone());
        let field = cx.new(|cx| {
            let mut f = RefField::with_placeholder(
                def.label.clone(),
                kind_dot(&def.ref_type),
                def.ref_type.clone(),
                st.value.clone(),
                placeholder,
                source,
                window,
                cx,
            );
            f.set_can_follow(st.problem.is_none() && !st.value.is_empty(), cx);
            f
        });
        let ref_type = def.ref_type.clone();
        let sub =
            cx.subscribe_in(&field, window, move |this: &mut Self, _, event: &RefEvent, window, cx| match event {
                RefEvent::Commit(name) => this.write(i, Some(name.to_string()), false, window, cx),
                RefEvent::Follow(name) => {
                    if let Some(id) = this.document.read(cx).store.find_typed(&ref_type, name) {
                        cx.emit(EditorEvent::Open(id));
                    }
                }
            });
        self._subscriptions.push(sub);
        Widget::Ref(field)
    }

    fn make_text(
        &mut self,
        i: usize,
        def: &PropertyDef,
        st: &PropState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        // An empty value shows the default it means as the placeholder (AP-PROP-38).
        let input = cx.new(|cx| {
            let mut input = text_input(def.default.clone(), window, cx);
            input.set_value(st.value.clone(), window, cx);
            input
        });
        let sub = cx.subscribe_in(&input, window, move |this: &mut Self, input, event: &TextInputEvent, window, cx| {
            // Text that arrives while the box has no keyboard focus came from assistive technology (SetValue): it
            // is entered as typed (AP-PROP-10).
            let assistive = matches!(event, TextInputEvent::Change) && !input.read(cx).focus_handle(cx).is_focused(window);
            if assistive || matches!(event, TextInputEvent::PressEnter { .. } | TextInputEvent::Blur) {
                let typed = input.read(cx).value().to_string();
                if let Some(value) = text_commit(&typed, &this.states[i].value) {
                    this.write(i, Some(value), false, window, cx);
                }
                if matches!(event, TextInputEvent::PressEnter { .. }) {
                    input.update(cx, |input, cx| input.select_all(window, cx));
                }
            }
        });
        self._subscriptions.push(sub);
        input
    }

    fn make_file(
        &mut self,
        i: usize,
        def: &PropertyDef,
        st: &PropState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Widget {
        let field = cx.new(|cx| PathField::new(def.label.clone(), st.value.clone(), def.default.clone(), window, cx));
        let sub = cx.subscribe_in(&field, window, move |this: &mut Self, _, event: &PathEvent, window, cx| match event {
            PathEvent::Commit(text) => {
                let typed = text.to_string();
                if typed != this.states[i].value {
                    this.write(i, Some(typed), false, window, cx);
                }
            }
            PathEvent::Browse => this.browse(i, window, cx),
        });
        self._subscriptions.push(sub);
        Widget::File(field)
    }

    fn make_suggest(
        &mut self,
        i: usize,
        def: &PropertyDef,
        st: &PropState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Widget {
        let field = cx.new(|cx| SuggestField::new(def.label.clone(), st.value.clone(), def.default.clone(), window, cx));
        let sub = cx.subscribe_in(&field, window, move |this: &mut Self, _, SuggestEvent::Commit(text), window, cx| {
            let typed = text.to_string();
            if typed != this.states[i].value {
                this.write(i, Some(typed), false, window, cx);
            }
        });
        self._subscriptions.push(sub);
        Widget::Suggest(field)
    }

    fn make_color(
        &mut self,
        i: usize,
        def: &PropertyDef,
        st: &PropState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Widget {
        let swatch =
            cx.new(|cx| ColorSwatch::new(def.label.clone(), values::color_rgba(&st.value), def.show_alpha, window, cx));
        swatch.update(cx, |field, cx| {
            field.set_recent_colors(self.recent_colors.clone(), cx);
            // The row has room to say the colour in words beside its well.
            field.set_hex_shown(true, cx);
        });
        let alpha = def.show_alpha;
        let sub = cx.subscribe_in(
            &swatch,
            window,
            move |this: &mut Self, swatch, ColorEvent::Change { rgba, continuous }, window, cx| {
                let hex = swatch.read(cx).from_hex();
                let next = values::color_write(&this.states[i].value, *rgba, alpha, hex);
                if next != this.states[i].value {
                    this.write(i, Some(next), *continuous, window, cx);
                }
            },
        );
        self._subscriptions.push(sub);
        Widget::Color(swatch)
    }

    fn make_lines(
        &mut self,
        i: usize,
        def: &PropertyDef,
        st: &PropState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Widget {
        let shape = lines::shape_of(def);
        let items = line_items(&st.value, shape);
        let label = SharedString::from(def.label.clone());
        let editor = cx.new(|cx| new_line_list(label, shape, items, window, cx));
        let editors = self.line_editors(i, def, shape, cx);
        editor.update(cx, |e, cx| e.set_editors(editors, window, cx));
        if shape == LineShape::SkinOverride {
            self.load_surfaces(i, window, cx);
        }
        let sub =
            cx.subscribe_in(&editor, window, move |this: &mut Self, _, LineListEvent::Change(items), window, cx| {
                let next = lines_value(items, &this.states[i].value, shape);
                this.write(i, Some(next), false, window, cx);
            });
        let open = cx.subscribe_in(&editor, window, move |this: &mut Self, _, LineListOpen(name), _, cx| {
            if let Some(id) = this.document.read(cx).store.find_typed("material", name) {
                cx.emit(EditorEvent::Open(id));
            }
        });
        self._subscriptions.push(sub);
        self._subscriptions.push(open);
        Widget::Lines(editor, shape)
    }

    /// Brings every editor made so far up to date with the states.
    pub(super) fn sync_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resync_parts();
        let keys: Vec<usize> = self.widgets.keys().copied().collect();
        for i in keys {
            self.sync_widget(i, window, cx);
        }
        // A model that changed has other surfaces (AP-LINE-12).
        let skins: Vec<usize> = self
            .widgets
            .iter()
            .filter(|(_, w)| matches!(w, Widget::Lines(_, LineShape::SkinOverride) | Widget::Slots(_)))
            .map(|(i, _)| *i)
            .collect();
        for i in skins {
            self.load_surfaces(i, window, cx);
        }
    }

    /// Property `i`'s editor shows its value, whether it's inherited, and whether the deffile disables it.
    pub(super) fn sync_widget(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(st), Some(prop)) = (self.states.get(i).cloned(), self.form.props.get(i)) else { return };
        let def = prop.def.clone();
        let disabled = st.disabled.then(|| self.disabled_reason(i));
        let inherited = st.inherited() && !st.own;
        match self.widgets.get(&i) {
            Some(Widget::Number(f)) => f.update(cx, |f, cx| {
                if f.value() != st.value.as_str() {
                    f.set_value(st.value.clone(), window, cx);
                }
                f.set_disabled(disabled, window, cx);
                f.set_inherited(inherited, cx);
            }),
            Some(Widget::Choice(f, _)) => {
                let (options, values, at) = Self::choice_items(&def, &st);
                f.update(cx, |f, cx| {
                    f.set_options(options, at, cx);
                    f.set_disabled(disabled, cx);
                    f.set_inherited(inherited, cx);
                });
                if let Some(Widget::Choice(_, held)) = self.widgets.get_mut(&i) {
                    *held = values;
                }
            }
            Some(Widget::Ref(f)) => f.update(cx, |f, cx| {
                if f.value() != st.value.as_str() {
                    f.set_value(st.value.clone(), window, cx);
                }
                f.set_can_follow(st.problem.is_none() && !st.value.is_empty(), cx);
                f.set_disabled(disabled, cx);
                f.set_inherited(inherited, cx);
            }),
            Some(Widget::Text(input)) => {
                let focused = input.read(cx).focus_handle(cx).is_focused(window);
                if !focused && input.read(cx).value() != st.value.as_str() {
                    input.update(cx, |input, cx| input.set_value(st.value.clone(), window, cx));
                }
            }
            Some(Widget::File(f)) => {
                let browse = self.browse_state(&def, cx);
                let locked = self.stock.is_some();
                f.update(cx, |f, cx| {
                    f.set_value(st.value.clone(), window, cx);
                    f.set_browse(browse, cx);
                    f.set_locked(locked, cx);
                    f.set_inherited(inherited, cx);
                });
            }
            Some(Widget::Suggest(f)) => {
                let (source, available, model) = self.suggest_source(&def, cx);
                let moved = self.suggest_for.insert(i, model.clone()) != Some(model);
                f.update(cx, |f, cx| {
                    f.set_value(st.value.clone(), window, cx);
                    if moved {
                        f.set_source(source, available, cx);
                    }
                    f.set_disabled(disabled, cx);
                    f.set_inherited(inherited, cx);
                });
            }
            Some(Widget::Slots(f)) => {
                let f = f.clone();
                let slots = self.slots_of(i, &st.value, cx);
                self.load_thumbs(i, &slots, window, cx);
                let thumbs = self.thumbs_shown();
                f.update(cx, |f, cx| {
                    f.set_slots(slots, cx);
                    f.set_thumbs(thumbs, cx);
                    f.set_disabled(disabled, cx);
                });
            }
            Some(Widget::Color(f)) => f.update(cx, |f, cx| {
                f.set_rgba(values::color_rgba(&st.value), window, cx);
                f.set_disabled(disabled, cx);
            }),
            Some(Widget::Lines(editor, shape)) => {
                let (shape, editor) = (*shape, editor.clone());
                let items = line_items(&st.value, shape);
                // A model that moved offers other bones and surfaces.
                let column = self.line_column_source(i, &def, shape, cx);
                editor.update(cx, |e, cx| {
                    if e.items() != items {
                        e.set_items(items, window, cx);
                    }
                    if let Some((source, available)) = column {
                        e.set_suggest_source(0, source, available, cx);
                    }
                    // The index moved: the ⚠ and → follow.
                    e.revalidate(cx);
                });
            }
            Some(Widget::Toggle(_)) | None => {}
        }
    }

    /// Puts the keyboard in property `i`'s editor.
    pub(super) fn focus_widget(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(i);
        let focus = self.widget_focus(i, cx);
        if let Some(focus) = focus {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    /// ↓ from the filter: the keyboard goes to the first row shown.
    pub(super) fn focus_first_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = super::deck::first_field(&self.deck) {
            self.list.reveal(0);
            self.ensure_widget(p, window, cx);
            self.focus_widget(p, window, cx);
        }
    }

    /// The Browse button: ready with where it opens, or disabled without an install (AP-PROP-58).
    fn browse_state(&self, def: &PropertyDef, cx: &App) -> Browse {
        if self.document.read(cx).root.is_some() {
            Browse::Ready(format!("Choose a file in {}", values::root_name(def)).into())
        } else {
            Browse::Disabled("Browsing needs the BO3 install. This is mock data.".into())
        }
    }

    /// Browse: the system picker, titled "Choose {label}", opening in the current file's folder (else the field's
    /// folder) with the deffile's file types; the file is stored relative to the field's folder.
    fn browse(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.document.read(cx).root.clone() else { return };
        let def = self.form.props[i].def.clone();
        let start = files::start_dir(&root, &def, &self.states[i].value);
        let types: Vec<winx::file_dialog::FileType> = files::file_types(&def)
            .into_iter()
            .map(|t| winx::file_dialog::FileType { name: t.name, patterns: t.patterns })
            .collect();
        let title = browse_title(&def.label);
        let pick = cx.guarded_spawn(move || winx::file_dialog::open_file(&title, Some(&start), &types));
        self.browse = Some(cx.spawn_in(window, async move |this, cx| {
            match pick.await {
                None => {}
                Some(Ok(Some(path))) => {
                    this.update_in(cx, |e, window, cx| e.picked(i, &path, window, cx)).ok();
                }
                Some(Ok(None)) => {}
                Some(Err(error)) => {
                    this.update(cx, |_, cx| cx.emit(EditorEvent::Status(format!("Couldn't open the file picker: {error}").into())))
                        .ok();
                }
            }
        }));
    }

    fn picked(&mut self, i: usize, path: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.document.read(cx).root.clone() else { return };
        match values::file_value(&root, &self.form.props[i].def, path) {
            Ok(value) => self.write(i, Some(value), false, window, cx),
            Err(message) => cx.emit(EditorEvent::Status(message.into())),
        }
    }

    /// Ctrl+Z with typing open in a field throws the typing away instead of undoing (AP-UNDO-14).
    pub(super) fn discard_typing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        for w in self.widgets.values() {
            let discarded = match w {
                Widget::Number(f) => f.update(cx, |f, cx| f.discard_typing(window, cx)),
                Widget::Ref(f) => f.update(cx, |f, cx| f.discard_typing(window, cx)),
                Widget::File(f) => f.update(cx, |f, cx| f.discard_typing(window, cx)),
                Widget::Suggest(f) => f.update(cx, |f, cx| f.discard_typing(window, cx)),
                _ => false,
            };
            if discarded {
                return true;
            }
        }
        self.discard_part_typing(window, cx) || self.revert_typing(window, cx)
    }
}

/// What a disabled row's tooltip says (AP-PROP-42). Naming the enabler (AP-EDT-13) needs the speculative deffile
/// search, which isn't wired yet.
pub const DISABLED: &str = "Disabled by a rule in this type's deffile for the asset's current values.";

/// What a text field commits on Enter or focus loss (AP-PROP-03): the typed text when it differs from the stored value,
/// else nothing.
pub(crate) fn text_commit(typed: &str, stored: &str) -> Option<String> {
    (typed != stored).then(|| typed.to_owned())
}

/// The value a dropdown pick stores (AP-PROP-13): the option's stored value at the picked index, never its label.
pub(crate) fn picked_value(values: &[String], index: usize) -> Option<String> {
    values.get(index).cloned()
}

/// The system picker's title for a file field (AP-PROP-17).
pub(crate) fn browse_title(label: &str) -> String {
    format!("Choose {label}")
}

/// A reference field's suggestions (AP-PROP-64): typed, the best 50 by rank; all, every asset of the type by name.
pub(crate) fn suggestions(store: &ap_model::store::AssetStore, ref_type: &str, q: &RefQuery) -> Vec<RefSuggestion> {
    let weapon_family = ref_type.eq_ignore_ascii_case("weapon") && store.schema(ref_type).is_none();
    let of_type: Vec<ap_model::view::RecordView<'_>> = store
        .records()
        .filter(|(_, r)| {
            ap_gdt::edits::eq_ignore_case(r.type_name(), ref_type)
                || weapon_family && ap_model::store::is_weapon_type(r.type_name())
        })
        .map(|(id, _)| ap_model::view::RecordView { store, id, problems: false })
        .collect();
    let detail = |v: &ap_model::view::RecordView<'_>| {
        let gdt = store.gdt(store.record(v.id).gdt()).file_name();
        gdt.strip_suffix(".gdt").unwrap_or(gdt).to_owned()
    };
    use ap_model::query::AssetView as _;
    match q {
        RefQuery::Typed(text) => query::suggest_refs(&of_type, text)
            .into_iter()
            .map(|v| RefSuggestion::new(v.name().to_owned(), detail(v)))
            .collect(),
        RefQuery::All => {
            let mut all: Vec<&ap_model::view::RecordView<'_>> = of_type.iter().collect();
            all.sort_by(|a, b| ap_gdf::ci::cmp_ignore_case(a.name(), b.name()));
            all.into_iter().map(|v| RefSuggestion::new(v.name().to_owned(), detail(v))).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(kind: PropertyKind) -> PropertyDef {
        PropertyDef::new("k", "K", "S", kind, "")
    }

    #[test]
    fn ap_prop_01_the_editor_follows_the_kind_and_the_text_sub_kind() {
        assert_eq!(kind_of(&def(PropertyKind::Number)), FieldKind::Number);
        assert_eq!(kind_of(&def(PropertyKind::Toggle)), FieldKind::Toggle);
        assert_eq!(kind_of(&def(PropertyKind::Choice)), FieldKind::Choice);
        assert_eq!(kind_of(&def(PropertyKind::AssetRef)), FieldKind::Ref);
        let mut text = def(PropertyKind::Text);
        assert_eq!(kind_of(&text), FieldKind::Text);
        text.text_editor = PropertyTextEditor::Lines;
        assert_eq!(kind_of(&text), FieldKind::Lines);
        text.text_editor = PropertyTextEditor::Color;
        assert_eq!(kind_of(&text), FieldKind::Color);
        text.text_editor = PropertyTextEditor::FileList;
        assert_eq!(kind_of(&text), FieldKind::FileList);
        text.text_editor = PropertyTextEditor::Bone;
        assert_eq!(kind_of(&text), FieldKind::Bone);
        text.text_editor = PropertyTextEditor::Lines;
        text.file_kind = ap_gdf::PropertyFileKind::Path;
        assert_eq!(kind_of(&text), FieldKind::Lines, "a Lines editor wins over a file kind");
        text.text_editor = PropertyTextEditor::Plain;
        assert_eq!(kind_of(&text), FieldKind::File);
    }

    #[test]
    fn ap_prop_13_a_stored_value_outside_the_labelled_list_reads_custom_for_an_extension_field() {
        let mut d = def(PropertyKind::Choice);
        d.choices = vec!["0".into(), "1".into()];
        d.choice_labels = Some(vec!["Off".into(), "On".into()]);
        let st = |v: &str| PropState { value: v.to_owned(), ..Default::default() };
        let (opts, at) = form::choice_options(&d, &st("1"));
        assert_eq!((opts[1].1.as_str(), at), ("On", Some(1)), "labels shown, values stored");
        let (opts, _) = form::choice_options(&d, &st("7"));
        assert_eq!(opts.last().map(|o| o.1.as_str()), Some("7"), "a deffile field shows the raw value");
        d.extension = "weapon-tech".into();
        let (opts, at) = form::choice_options(&d, &st("7"));
        assert_eq!((opts.last().map(|o| o.1.as_str()), at), (Some("custom: 7"), Some(2)));
        assert_eq!(opts.last().map(|o| o.0.as_str()), Some("7"), "and stores the value itself");
    }

    #[test]
    fn ap_line_04_a_list_writes_back_in_the_shape_of_its_value() {
        let items = [LineItem::line(" tag_a "), LineItem::line(""), LineItem::line("tag_b")];
        assert_eq!(lines_value(&items, "tag_x\\r\\ntag_y", LineShape::Bone), "tag_a\\r\\ntag_b");
        let pairs = [LineItem::pair("mtl_a", "nodraw")];
        assert_eq!(lines_value(&pairs, "", LineShape::SkinOverride), "mtl_a nodraw\\r\\n");
        assert_eq!(line_items("mtl_a nodraw\\r\\nmtl_b mtl_c", LineShape::SkinOverride)[1], LineItem::pair("mtl_b", "mtl_c"));
    }

    #[test]
    fn ap_prop_03_a_text_field_commits_only_what_changed() {
        assert_eq!(text_commit("same", "same"), None);
        assert_eq!(text_commit("", "x"), Some(String::new()), "clearing a field is a change");
        assert_eq!(text_commit("new", "old"), Some("new".into()));
    }

    #[test]
    fn ap_prop_13_a_pick_stores_the_value_at_its_index_not_the_label() {
        let mut d = def(PropertyKind::Choice);
        d.choices = vec!["0".into(), "1".into()];
        d.choice_labels = Some(vec!["Off".into(), "On".into()]);
        let st = PropState { value: "0".into(), ..Default::default() };
        let (_, values, _) = AssetEditor::choice_items(&d, &st);
        assert_eq!(picked_value(&values, 1).as_deref(), Some("1"));
        assert_eq!(picked_value(&values, 9), None);
    }

    #[test]
    fn ap_prop_17_the_picker_is_titled_with_the_field_label() {
        assert_eq!(browse_title("Collision map"), "Choose Collision map");
    }

    #[test]
    fn ap_prop_14_and_15_references_resolve_against_the_loaded_store() {
        use crate::editor::ref_exists;
        use crate::test_assets::{root, store};
        let s = store(
            &[
                root("gun_a", "xmodel", &[]),
                root("gun_ab", "xmodel", &[]),
                root("h1_ak47_mp", "bulletweapon", &[]),
                root("fx_boom", "fx", &[]),
            ],
            &[],
        );
        // The type must match (AP-PROP-14): gun_a is an xmodel, not an fx.
        assert!(ref_exists(&s, "xmodel", "gun_a"));
        assert!(!ref_exists(&s, "fx", "gun_a"));
        assert!(!ref_exists(&s, "xmodel", "gun_b"));
        // weapon takes any weapon type and no other (AP-PROP-15).
        assert!(ref_exists(&s, "weapon", "h1_ak47_mp"));
        assert!(!ref_exists(&s, "weapon", "gun_a"));
        let names = |v: Vec<RefSuggestion>| v.iter().map(|x| x.name.to_string()).collect::<Vec<_>>();
        assert_eq!(names(suggestions(&s, "weapon", &RefQuery::All)), ["h1_ak47_mp"]);
        assert_eq!(names(suggestions(&s, "xmodel", &RefQuery::All)), ["gun_a", "gun_ab"]);
        assert_eq!(names(suggestions(&s, "xmodel", &RefQuery::Typed("gun".into()))), ["gun_a", "gun_ab"]);
        assert!(suggestions(&s, "fx", &RefQuery::Typed("gun".into())).is_empty());
    }
}
