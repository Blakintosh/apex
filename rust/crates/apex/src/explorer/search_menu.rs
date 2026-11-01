//! The search dropdown behind the box's button and Ctrl+Shift+F (AP-BRW-29): the Explorer's query in a box with its
//! results as you type, and beside them the fields that write the query (AP-BRW-25): Type pills, a GDT field, Property
//! (key, comparison, value) and Only pills. Enter opens the chosen result and leaves the Explorer alone; Ctrl+Enter gives
//! the Explorer the query, where it stays until cleared; Esc drops it.
//!
//! The query is the text in the box. A field reads it into chips, changes the chips and writes the text back, so the
//! fields, the box and the results always agree.

use ap_model::chips::QueryChips;
use ap_model::query::{self, Matcher, TokenKind};
use ap_model::record::RecordId;
use titanium::actions::Focusable as _;
use titanium::prelude::*;

use titanium::actions::gpui::{App, Window};

use super::suggest::{self, Key, Pick, Reply};
use super::suggest_view::{self, Anchor, PickFn};
use super::{Explorer, NO_MATCH, glyph_of, kind_of};
use crate::document::Document;
use crate::workbench::Workbench;

/// The keys the dropdown answers to, written the way every hint in Apex writes them: the key, then what it does.
pub const HINT: &str = "↑↓ Choose · Enter Open · Ctrl+Enter";

/// How many types are offered as pills (the busiest; the query's own join them).
const TYPE_PILLS: usize = 9;

/// The comparisons the Property field offers (AP-BRW-25).
pub const PROP_OPS: [&str; 7] = ["=", "!=", ">", ">=", "<", "<=", "~"];

struct SearchMenu {
    explorer: Entity<Explorer>,
    bench: WeakEntity<Workbench>,
    document: Entity<Document>,
    rows: Vec<RecordId>,
    total: usize,
    me: WeakEntity<SearchMenu>,
    /// The palette's search field, which the fields write.
    input: Option<Entity<TextInput>>,
    gdt: Entity<TextInput>,
    prop_key: Entity<TextInput>,
    prop_value: Entity<TextInput>,
    op: &'static str,
    /// The busiest types, in the order they stay in while the menu is open.
    types: Vec<String>,
    /// The search field's suggestions (suggest.rs), which this answers the keys of while the field has the keyboard.
    suggest: Pick,
    _gdt_events: Subscription,
    _keys: Option<Subscription>,
}

/// Opens the dropdown over the window, on the Explorer's query. Deferred a beat, so a command that opens it from inside
/// the workbench's own update can still read the workbench.
pub fn open(explorer: &Entity<Explorer>, bench: &Entity<Workbench>, window: &mut Window, cx: &mut App) {
    let (explorer, bench) = (explorer.clone(), bench.clone());
    window.defer(cx, move |window, cx| {
        if titanium::overlay::is_dialog_open(window, cx) {
            return;
        }
        let Some(document) = bench.read(cx).document.clone() else { return };
        // A space after what is there, so the next word typed is a new one.
        let mut initial = explorer.read(cx).query_text();
        if !initial.is_empty() {
            initial.push(' ');
        }
        let types: Vec<String> =
            explorer.read(cx).filter_options(cx).types.iter().take(TYPE_PILLS).map(|t| t.label.clone()).collect();
        let gdt = cx.new(|cx| text_input("GDT name", window, cx));
        let prop_key = cx.new(|cx| text_input("Any property", window, cx));
        let prop_value = cx.new(|cx| text_input("value", window, cx));
        let source = cx.new(|cx| {
            // A space after a GDT name ends it: it becomes a chip.
            let events = cx.subscribe_in(&gdt, window, |this: &mut SearchMenu, _, event: &TextInputEvent, window, cx| {
                if matches!(event, TextInputEvent::Change) {
                    let text = this.gdt.read(cx).value().to_string();
                    if text.ends_with(char::is_whitespace) && !text.trim().is_empty() {
                        this.commit_gdt(window, cx);
                    }
                }
            });
            SearchMenu {
                explorer,
                bench: bench.downgrade(),
                document,
                rows: Vec::new(),
                total: 0,
                me: cx.weak_entity(),
                input: None,
                gdt: gdt.clone(),
                prop_key,
                prop_value,
                op: "=",
                types,
                suggest: Pick::default(),
                _gdt_events: events,
                _keys: None,
            }
        });
        // The palette handles ↑↓, Tab and Enter itself, before a side panel could see them: the suggestions take
        // them first, while the search field has the keyboard and a list is showing.
        let keys = {
            let me = source.downgrade();
            cx.intercept_keystrokes(move |event, window, cx| {
                let ks = &event.keystroke;
                let Some(key) = Key::of(ks).map(SearchKey::List).or_else(|| backspace_key(ks)) else { return };
                if me.update(cx, |s, cx| s.on_key(key, window, cx)).unwrap_or(false) {
                    cx.stop_propagation();
                }
            })
        };
        source.update(cx, |s, _| s._keys = Some(keys));
        titanium::overlay::open_palette_with(source, initial, window, cx);
    });
}

/// A key the search field answers to besides typing.
#[derive(Clone, Copy)]
enum SearchKey {
    List(Key),
    Backspace,
}

fn backspace_key(keystroke: &titanium::actions::gpui::Keystroke) -> Option<SearchKey> {
    (keystroke.key == "backspace" && !keystroke.modifiers.modified()).then_some(SearchKey::Backspace)
}

/// Reads the palette's text into chips, lets `change` edit them, and writes the text back when it changed anything.
fn edit(input: &Entity<TextInput>, window: &mut Window, cx: &mut App, change: impl FnOnce(&mut QueryChips) -> bool) {
    let text = input.read(cx).value().to_string();
    let mut chips = QueryChips::new();
    chips.set_query(&text);
    if change(&mut chips) {
        let next = chips.query();
        input.update(cx, |i, cx| i.set_value(next, window, cx));
    }
}

/// The chip a GDT word makes: its short name, the way the Filters popover writes it.
pub fn gdt_chip(word: &str) -> String {
    let word = word.trim().trim_matches('"');
    let word = word.strip_prefix("gdt:").unwrap_or(word);
    let short = query::short_gdt(word);
    if short.contains(' ') { format!("gdt:\"{short}\"") } else { format!("gdt:{short}") }
}

/// The chip the Property fields make; no key tests any property. `None` when both are empty.
pub fn prop_chip(key: &str, op: &str, value: &str) -> Option<String> {
    let (key, value) = (key.trim(), value.trim());
    if key.is_empty() && value.is_empty() {
        return None;
    }
    let value = if value.contains(' ') && !value.starts_with('"') { format!("\"{value}\"") } else { value.to_owned() };
    Some(if value.is_empty() { format!("prop:{key}") } else { format!("prop:{key}{op}{value}") })
}

impl SearchMenu {
    /// Each word in the GDT field becomes a `gdt:` chip.
    fn commit_gdt(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let Some(input) = self.input.clone() else { return false };
        let words = query::tokenize(&self.gdt.read(cx).value());
        if words.is_empty() {
            return false;
        }
        self.gdt.update(cx, |i, cx| i.set_value("", window, cx));
        edit(&input, window, cx, |chips| {
            let mut added = false;
            for word in &words {
                added |= chips.add(&gdt_chip(word));
            }
            added
        });
        true
    }

    /// Enter in the Property fields makes the `prop:` chip.
    fn commit_prop(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let Some(input) = self.input.clone() else { return false };
        let (key, value) = (self.prop_key.read(cx).value().to_string(), self.prop_value.read(cx).value().to_string());
        let Some(raw) = prop_chip(&key, self.op, &value) else { return false };
        self.prop_key.update(cx, |i, cx| i.set_value("", window, cx));
        self.prop_value.update(cx, |i, cx| i.set_value("", window, cx));
        edit(&input, window, cx, |chips| chips.add(&raw));
        true
    }

    /// The search field's text when it has the keyboard and the caret is at its end.
    fn typed(&self, window: &Window, cx: &App) -> Option<String> {
        let input = self.input.as_ref()?;
        let field = input.read(cx);
        let text = field.value().to_string();
        let at_end = field.cursor() == text.len() && field.selected_range().is_empty();
        (at_end && field.focus_handle(cx).is_focused(window)).then_some(text)
    }

    /// A key while the search field has the keyboard: true when the suggestions or the filter-removing Backspace took it.
    fn on_key(&mut self, key: SearchKey, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(text) = self.typed(window, cx) else { return false };
        let Some(input) = self.input.clone() else { return false };
        let options = self.explorer.read(cx).filter_options(cx);
        let next = match key {
            SearchKey::Backspace => match suggest::backspace_filter(&text) {
                Some(next) => next,
                None => return false,
            },
            SearchKey::List(key) => match self.suggest.press(key, &text, &options) {
                Reply::Pass => return false,
                Reply::Taken => {
                    cx.notify();
                    return true;
                }
                Reply::Complete(next) => next,
            },
        };
        input.update(cx, |i, cx| i.replace_all(next, window, cx));
        cx.notify();
        true
    }

    /// The suggestion popup for what is typed in the search field, drawn beside the fields.
    fn suggestion_popup(&mut self, input: &Entity<TextInput>, window: &Window, cx: &mut App) -> Option<AnyElement> {
        let typed = self.typed(window, cx)?;
        let options = self.explorer.read(cx).filter_options(cx);
        let (suggestions, selected) = self.suggest.view(&typed, &options)?;
        let (me, input) = (self.me.clone(), input.clone());
        let pick: PickFn = std::rc::Rc::new(move |i, window, cx| {
            let typed = input.read(cx).value().to_string();
            let suggestions = me
                .update(cx, |s, cx| {
                    let options = s.explorer.read(cx).filter_options(cx);
                    s.suggest.view(&typed, &options).map(|v| v.0)
                })
                .ok()
                .flatten();
            if let Some(next) = suggestions.and_then(|s| suggest::complete(&typed, &s, i)) {
                me.update(cx, |s, _| s.suggest.completed()).ok();
                input.update(cx, |field, cx| {
                    field.replace_all(next, window, cx);
                    field.focus(window, cx);
                });
            }
        });
        Some(suggest_view::popup(&suggestions, selected, Anchor::Beside, pick, cx))
    }

    fn field_focused(&self, field: &Entity<TextInput>, window: &Window, cx: &App) -> bool {
        field.read(cx).focus_handle(cx).is_focused(window)
    }
}

/// A child that takes the room its neighbours leave.
fn grow(child: impl IntoElement) -> impl IntoElement {
    vstack().grow().child(child)
}

fn label(name: &'static str) -> impl IntoElement {
    text(Text::Caption, name).fg(Fg::Subtle)
}

impl PaletteSource for SearchMenu {
    fn items(&mut self, text: &str, cx: &mut App) -> Vec<PaletteItem> {
        let mut tokens = query::parse(text);
        self.explorer.read(cx).existing.mark(&mut tokens);
        let doc = self.document.read(cx);
        let mut matcher = Matcher::new(&tokens);
        let views: Vec<_> = doc.store.records().map(|(id, _)| doc.view(id)).filter(|v| matcher.matches(v)).collect();
        let groups = vec![views.iter().collect::<Vec<_>>()];
        let (top, total) = query::menu_top(&groups, query::first_name_word(&tokens));
        self.total = total;
        self.rows = top.iter().map(|v| v.id).collect();
        top.iter()
            .map(|v| {
                let rec = doc.store.record(v.id);
                let gdt = query::short_gdt(doc.store.gdt(rec.gdt()).name());
                PaletteItem {
                    title: rec.name().to_owned().into(),
                    detail: format!("{} · {gdt}", rec.type_name()).into(),
                    mono: true,
                    glyph: Some(glyph_of(rec.type_name()).into()),
                    glyph_kind: kind_of(rec.type_name()),
                    ..Default::default()
                }
            })
            .collect()
    }

    fn run(&mut self, index: usize, window: &mut Window, cx: &mut App) {
        let Some(&id) = self.rows.get(index) else { return };
        self.bench.update(cx, |b, cx| b.open_asset(id, false, window, cx)).ok();
    }

    fn accept_query(&mut self, text: &str, window: &mut Window, cx: &mut App) -> bool {
        // Whatever is half-typed in the GDT and Property fields counts when the menu is applied.
        let mut text = text.trim().to_owned();
        let mut extra = Vec::new();
        for word in query::tokenize(&self.gdt.read(cx).value()) {
            extra.push(gdt_chip(&word));
        }
        let (key, value) = (self.prop_key.read(cx).value().to_string(), self.prop_value.read(cx).value().to_string());
        extra.extend(prop_chip(&key, self.op, &value));
        for raw in extra {
            text = format!("{raw} {text}").trim().to_owned();
        }
        self.explorer.update(cx, |e, cx| e.set_query(&text, window, cx));
        true
    }

    fn closed(&mut self, window: &mut Window, cx: &mut App) {
        if !titanium::overlay::is_dialog_open(window, cx) {
            self.bench.update(cx, |b, cx| b.refocus(window, cx)).ok();
        }
    }

    fn attach(&mut self, input: Entity<TextInput>, _: &mut App) {
        self.input = Some(input);
    }

    fn intercept_enter(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let (gdt, key, value) = (self.gdt.clone(), self.prop_key.clone(), self.prop_value.clone());
        if self.field_focused(&gdt, window, cx) {
            self.commit_gdt(window, cx);
            return true;
        }
        if self.field_focused(&key, window, cx) || self.field_focused(&value, window, cx) {
            self.commit_prop(window, cx);
            return true;
        }
        false
    }

    fn side(&mut self, text: &str, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let input = self.input.clone()?;
        let mut chips = QueryChips::new();
        chips.set_query(text);
        // The busiest types, then any the query filters by that are not among them.
        let mut types = self.types.clone();
        for c in chips.chips().iter().filter(|c| c.kind() == TokenKind::Type) {
            if !types.iter().any(|t| t.eq_ignore_ascii_case(&c.token.value)) {
                types.push(c.token.value.clone());
            }
        }
        let pill = |id: SharedString, name: String, raw: String, input: &Entity<TextInput>, chips: &QueryChips, intent: Intent| {
            let input = input.clone();
            let on = chips.contains(&raw);
            FilterChip::new(id, name, intent)
                .active(on)
                .on_toggle(move |window, cx| edit(&input, window, cx, |c| c.toggle(&raw)))
        };
        let type_pills = types
            .iter()
            .enumerate()
            .map(|(i, t)| pill(format!("search-type-{i}").into(), t.clone(), format!("type:{t}"), &input, &chips, Intent::Accent));
        let gdt_pills = chips
            .chips()
            .iter()
            .filter(|c| c.kind() == TokenKind::Gdt)
            .enumerate()
            .map(|(i, c)| pill(format!("search-gdt-{i}").into(), c.token.value.clone(), c.raw().to_owned(), &input, &chips, Intent::Accent))
            .collect::<Vec<_>>();
        let me = self.me.clone();
        let ops: Vec<MenuEntry> = PROP_OPS
            .iter()
            .map(|&o| {
                let me = me.clone();
                MenuEntry::item(o, move |_, cx| {
                    me.update(cx, |s, cx| {
                        s.op = o;
                        cx.notify();
                    })
                    .ok();
                })
                .radio(self.op == o)
            })
            .collect();
        let only = |id: &'static str, name: &'static str, raw: &'static str, intent: Intent| {
            pill(id.into(), name.to_owned(), raw.to_owned(), &input, &chips, intent)
        };
        let list = self.suggestion_popup(&input, window, cx);
        let fields =
            vstack()
                .gap(Space::S3)
                .child(
                    vstack()
                        .gap(Space::S1)
                        .child(label("Type"))
                        .child(hstack().gap(Space::S1).wrap().children(type_pills)),
                )
                .child(
                    vstack()
                        .gap(Space::S1)
                        .child(label("GDT · space separates several"))
                        .children((!gdt_pills.is_empty()).then(|| hstack().gap(Space::S1).wrap().children(gdt_pills)))
                        .child(TextField::new(&self.gdt).mono()),
                )
                .child(
                    vstack().gap(Space::S1).child(label("Property")).child(
                        hstack()
                            .gap(Space::S1)
                            .align(Align::Center)
                            .child(grow(TextField::new(&self.prop_key).mono()))
                            .child(
                                MenuButton::new("search-prop-op", self.op, ops)
                                    .size(ControlSize::Compact)
                                    .accessible_name("Comparison"),
                            )
                            .child(grow(TextField::new(&self.prop_value).mono())),
                    ),
                )
                .child(
                    vstack().gap(Space::S1).child(label("Only")).child(
                        hstack()
                            .gap(Space::S1)
                            .wrap()
                            .child(only("search-only-changed", "Changed", "is:changed", Intent::Caution))
                            .child(only("search-only-off-default", "Off-default", "is:off-default", Intent::Accent))
                            .child(only("search-only-problems", "Problems", "is:problems", Intent::Danger)),
                    ),
                );
        Some(suggest_view::hang(fields, list))
    }

    fn placeholder(&self) -> SharedString {
        "Name, or type: gdt: prop: is:".into()
    }

    fn label(&self) -> SharedString {
        "Search assets".into()
    }

    fn footer(&self, _: &str, items: &[PaletteItem]) -> SharedString {
        if items.is_empty() {
            return NO_MATCH.into();
        }
        format!("{}  ·  {HINT}", query::menu_count_text(self.total)).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_brw_25_a_gdt_word_becomes_its_short_name_chip() {
        assert_eq!(gdt_chip("zm_weapons"), "gdt:zm_weapons");
        assert_eq!(gdt_chip("gdt:zm_weapons"), "gdt:zm_weapons");
        assert_eq!(gdt_chip("weapons/zm_weapons.gdt"), "gdt:zm_weapons");
        assert_eq!(gdt_chip(r"gdt:zm\mp weapons.gdt"), "gdt:\"mp weapons\"");
    }

    #[test]
    fn ap_brw_25_the_property_fields_make_one_chip_or_none() {
        assert_eq!(prop_chip("", "=", ""), None);
        assert_eq!(prop_chip("damage", "=", ""), Some("prop:damage".into()));
        assert_eq!(prop_chip("damage", ">=", "100"), Some("prop:damage>=100".into()));
        assert_eq!(prop_chip("", "=", "5"), Some("prop:=5".into()));
        assert_eq!(prop_chip("displayName", "~", "AK 47"), Some("prop:displayName~\"AK 47\"".into()));
    }

    #[test]
    fn ap_brw_25_a_field_toggles_its_chip_in_the_text_and_keeps_the_words() {
        let mut chips = QueryChips::new();
        chips.set_query("ak47");
        assert!(chips.toggle("type:weapon"));
        assert_eq!(chips.query(), "type:weapon ak47");
        let mut again = QueryChips::new();
        again.set_query(&chips.query());
        assert!(again.toggle("type:weapon"));
        assert_eq!(again.query(), "ak47");
        let mut gdts = QueryChips::new();
        gdts.set_query("gdt:a");
        assert!(gdts.add(&gdt_chip("b")));
        assert_eq!(gdts.query(), "gdt:a gdt:b");
        assert!(!gdts.add(&gdt_chip("B")), "the same GDT twice is one chip");
    }
}
