//! The value editors of the form (AP-PROP-01): one per property, made the first time its row is drawn and kept while
//! the tab is open. They never write a value themselves; their events come here, and every edit goes through
//! `AssetEditor::write` (the store, undo, the problem index).

use std::rc::Rc;

use ap_gdf::{PropertyDef, PropertyKind, PropertyTextEditor};
use ap_model::lines::{self, LineShape};
use ap_model::query;
use titanium::actions::Focusable as _;
use titanium::prelude::*;

use super::form::{self, PropState};
use super::{AssetEditor, EditorEvent, number, values};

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
        // File lists and bones are typed for now; their suggestion lists (AP-PROP-19, -59..62) come with the file probe.
        PropertyKind::Text => FieldKind::Text,
    }
}

/// A property's editor.
pub enum Widget {
    Number(Entity<ScrubNumber>),
    /// The options' stored values, in the order the field lists them.
    Choice(Entity<ChoiceField>, Vec<String>),
    Ref(Entity<RefField>),
    Text(Entity<TextInput>),
    File(Entity<TextInput>),
    Color(Entity<ColorSwatch>),
    Lines(Entity<LineListEditor>, LineShape),
    /// A checkbox, drawn fresh each frame.
    Toggle,
}

/// The Asset kind's dot for a reference field.
pub(crate) fn kind_dot(type_name: &str) -> Kind {
    crate::explorer::kind_of(type_name).unwrap_or(Kind::A)
}

/// A line list's items as the editor lists them: lines, or skinOverride's pairs.
fn line_items(value: &str, shape: LineShape) -> Vec<LineItem> {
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

impl AssetEditor {
    /// Property `i`'s editor, made now if it hasn't been.
    pub(super) fn ensure_widget(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.widgets.contains_key(&i) {
            return;
        }
        let Some(prop) = self.form.props.get(i) else { return };
        let def = prop.def.clone();
        let st = self.states[i].clone();
        let widget = match kind_of(&def) {
            FieldKind::Number => self.make_number(i, &def, &st, window, cx),
            FieldKind::Toggle => Widget::Toggle,
            FieldKind::Choice => self.make_choice(i, &def, &st, window, cx),
            FieldKind::Ref => self.make_ref(i, &def, &st, window, cx),
            FieldKind::Lines => self.make_lines(i, &def, &st, window, cx),
            FieldKind::File => Widget::File(self.make_text(i, &def, &st, window, cx)),
            FieldKind::Color => self.make_color(i, &def, &st, window, cx),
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
            let mut f = ScrubNumber::new(def.label.clone(), st.value.clone(), window, cx);
            f.set_integer(def.is_integer);
            f
        });
        if let Some(range) =
            def.has_range().then(|| format!("Range {} – {}", form::range_bound(def.min), form::range_bound(def.max)))
        {
            field.update(cx, |f, cx| f.set_range(Some(range.into()), cx));
        }
        let (step, integer) = (number::step_of(def), def.is_integer);
        let sub = cx.subscribe_in(&field, window, move |this: &mut Self, _, event: &ScrubEvent, window, cx| {
            let value = this.states[i].value.clone();
            match event {
                ScrubEvent::Step { steps, continuous } => {
                    if let Some(next) = number::stepped(&value, step, integer, *steps) {
                        this.write(i, Some(next), *continuous, window, cx);
                    }
                }
                ScrubEvent::Commit(text) => match number::committed(&value, text) {
                    Ok(Some(next)) => this.write(i, Some(next), false, window, cx),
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
                Some(Widget::Choice(_, values)) => values.get(*k).cloned(),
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
        let field = cx.new(|cx| {
            let mut f = RefField::new(
                def.label.clone(),
                kind_dot(&def.ref_type),
                def.ref_type.clone(),
                st.value.clone(),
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
            if matches!(event, TextInputEvent::PressEnter { .. } | TextInputEvent::Blur) {
                let typed = input.read(cx).value().to_string();
                if typed != this.states[i].value {
                    this.write(i, Some(typed), false, window, cx);
                }
                if matches!(event, TextInputEvent::PressEnter { .. }) {
                    input.update(cx, |input, cx| input.select_all(window, cx));
                }
            }
        });
        self._subscriptions.push(sub);
        input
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
        let alpha = def.show_alpha;
        let sub = cx.subscribe_in(
            &swatch,
            window,
            move |this: &mut Self, _, ColorEvent::Change { rgba, continuous }, window, cx| {
                let next = values::color_write(&this.states[i].value, *rgba, alpha);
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
        let editor = cx.new(|cx| match shape {
            LineShape::SkinOverride => LineListEditor::pairs(
                def.label.clone(),
                ["Surface material".into(), "Override".into()],
                ["Surface material".into(), "Replacement".into()],
                items,
                window,
                cx,
            ),
            LineShape::Material => LineListEditor::lines(def.label.clone(), "Add a material", items, window, cx),
            LineShape::Bone => LineListEditor::lines(def.label.clone(), "Add a tag", items, window, cx),
            LineShape::Plain => LineListEditor::lines(def.label.clone(), "Add a line", items, window, cx),
        });
        let sub =
            cx.subscribe_in(&editor, window, move |this: &mut Self, _, LineListEvent::Change(items), window, cx| {
                let lines: Vec<String> = items
                    .iter()
                    .map(|item| match &item.second {
                        Some(second) => lines::join_pair(&item.text, second),
                        None => item.text.trim().to_owned(),
                    })
                    .filter(|l| !l.is_empty())
                    .collect();
                let next = lines::compose(&lines, &this.states[i].value, shape);
                this.write(i, Some(next), false, window, cx);
            });
        self._subscriptions.push(sub);
        Widget::Lines(editor, shape)
    }

    /// Brings every editor made so far up to date with the states.
    pub(super) fn sync_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keys: Vec<usize> = self.widgets.keys().copied().collect();
        for i in keys {
            self.sync_widget(i, window, cx);
        }
    }

    /// Property `i`'s editor shows its value, whether it's inherited, and whether the deffile disables it.
    pub(super) fn sync_widget(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(st), Some(prop)) = (self.states.get(i).cloned(), self.form.props.get(i)) else { return };
        let def = prop.def.clone();
        let disabled = st.disabled.then(|| SharedString::from(self.disabled_text()));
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
            Some(Widget::Text(input) | Widget::File(input)) => {
                let focused = input.read(cx).focus_handle(cx).is_focused(window);
                if !focused && input.read(cx).value() != st.value.as_str() {
                    input.update(cx, |input, cx| input.set_value(st.value.clone(), window, cx));
                }
            }
            Some(Widget::Color(f)) => f.update(cx, |f, cx| {
                f.set_rgba(values::color_rgba(&st.value), window, cx);
                f.set_disabled(disabled, cx);
            }),
            Some(Widget::Lines(editor, shape)) => {
                let items = line_items(&st.value, *shape);
                editor.update(cx, |e, cx| {
                    if e.items() != items {
                        e.set_items(items, window, cx);
                    }
                });
            }
            Some(Widget::Toggle) | None => {}
        }
    }

    /// Puts the keyboard in property `i`'s editor.
    pub(super) fn focus_widget(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(i);
        let focus = match self.widgets.get(&i) {
            Some(Widget::Number(f)) => Some(f.read(cx).focus_handle(cx)),
            Some(Widget::Choice(f, _)) => Some(f.read(cx).focus_handle(cx)),
            Some(Widget::Ref(f)) => Some(f.read(cx).focus_handle(cx)),
            Some(Widget::Text(f) | Widget::File(f)) => Some(f.read(cx).focus_handle(cx)),
            Some(Widget::Color(f)) => Some(f.read(cx).focus_handle(cx)),
            Some(Widget::Lines(f, _)) => Some(f.read(cx).focus_handle(cx)),
            Some(Widget::Toggle) | None => None,
        };
        if let Some(focus) = focus {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    /// ↓ from the filter: the keyboard goes to the first row shown.
    pub(super) fn focus_first_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.lines.iter().find_map(|l| match l {
            super::form::Line::Prop(p) => Some(*p),
            super::form::Line::Vector(parts) => parts.first().copied(),
            _ => None,
        });
        if let Some(p) = first {
            self.list.reveal(0);
            self.ensure_widget(p, window, cx);
            self.focus_widget(p, window, cx);
        }
    }

    /// A file field: the path (escaped backslashes shown once, AP-PROP-16) and Browse.
    pub(super) fn file_field(&self, i: usize, input: &Entity<TextInput>, cx: &mut Context<Self>) -> AnyElement {
        let def = &self.form.props[i].def;
        let has_install = self.document.read(cx).root.is_some();
        let mut browse =
            IconButton::new(("browse", i), Icon::Folder, format!("Choose a file in {}", values::root_name(def)))
                .size(ControlSize::Compact);
        if has_install {
            let this = cx.entity();
            browse = browse.on_click(move |_, window, cx| this.update(cx, |e, cx| e.browse(i, window, cx)));
        } else {
            browse = browse.disabled("Browsing needs the BO3 install.");
        }
        hstack()
            .gap(Space::S1)
            .align(Align::Center)
            .child(vstack().grow().child(TextField::new(input).mono().locked(self.stock.is_some())))
            .child(browse)
            .into_any_element()
    }

    /// Browse: the system picker, titled "Choose {label}"; the file is stored relative to the field's folder.
    fn browse(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.form.props[i].def.label.clone();
        let pick = titanium::app::pick_file(format!("Choose {label}").into(), cx);
        self.browse = Some(cx.spawn_in(window, async move |this, cx| {
            if let Some(path) = pick.await {
                this.update_in(cx, |e, window, cx| e.picked(i, &path, window, cx)).ok();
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
                _ => false,
            };
            if discarded {
                return true;
            }
        }
        false
    }
}

/// What a disabled row's tooltip says (AP-PROP-42). Naming the enabler (AP-EDT-13) needs the speculative deffile
/// search, which isn't wired yet.
pub const DISABLED: &str = "Disabled by a rule in this type's deffile for the asset's current values.";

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
