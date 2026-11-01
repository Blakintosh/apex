//! The Explorer's pane as the workbench draws it, and the commands that act on it (AP-BRW-09, 16, 23, 25, 28, 29;
//! AP-CMD-45; AP-SHELL-09, 38): the search box with its chips, the section line (what is listed, Filters, Group, ⋯), the
//! type facets, the tree or its empty line, and the status bar's problems link.

use std::rc::Rc;

use ap_model::query;
use titanium::prelude::*;

use titanium::actions::gpui::{App, Window};

use super::filters::{self, Line};
use super::suggest;
use super::suggest_view::{self, Anchor, PickFn};
use super::{Explorer, Grouping};
use crate::commands::{self, Command};
use crate::workbench::Workbench;

/// The Filters popover's width.
const FILTERS_WIDTH: f32 = 300.0;

impl Explorer {
    /// The lists the Filters popover offers, worked out once per change of the document.
    pub(super) fn filter_options(&self, cx: &App) -> Rc<filters::Options> {
        if let Some(have) = self.options.borrow().as_ref() {
            return have.clone();
        }
        let made = Rc::new(self.document.as_ref().map(|d| filters::options_of(&d.read(cx).store)).unwrap_or_default());
        *self.options.borrow_mut() = Some(made.clone());
        made
    }
}

impl Workbench {
    /// The Explorer card: search, section line, facets, then the rows (or what an empty result says).
    pub(crate) fn render_explorer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let explorer = self.explorer.clone();
        let chips_target = self.explorer.clone();
        let bench = cx.entity();
        let menu_bench = cx.entity();
        let suggestions = self.explorer.update(cx, |e, cx| e.suggestions(cx));
        let e = self.explorer.read(cx);
        let grouped_by_type = e.grouping() == Grouping::Type;
        let search = ChipSearchField::new("explorer-search", "Search assets", &e.input, e.chips())
            .placeholder("Name, or type: gdt: prop: is:")
            .trailing(
                IconButton::new("explorer-search-menu", Icon::Filter, "Search menu (Ctrl+Shift+F)")
                    .tab_stop(false)
                    .size(ControlSize::Compact)
                    .on_click(move |_, window, cx| {
                        menu_bench.update(cx, |b, cx| b.run(Command::SearchAssets, window, cx));
                    }),
            )
            .on_event(move |event, window, cx| chips_target.update(cx, |e, cx| e.chip_event(event, window, cx)));
        let note = e.note.clone();
        let empty = e.empty.clone();
        let filtered = e.has_filter();
        let no_rows = e.rows.is_empty();
        let loading = e.loading_line().filter(|_| matches!(self.install, crate::workbench::Install::Loading));
        let facets = self.facet_row(cx);
        // ── Stock (stock/): the source filter and the cards under the search ──
        let stock_extras = crate::stock::explorer::extras(&self.explorer, cx);
        let tree: AnyElement = match empty {
            _ if loading.is_some() && no_rows => vstack()
                .grow()
                .align(Align::Center)
                .pad(Space::S6)
                .child(text(Text::Caption, loading.unwrap_or_default()).fg(Fg::Subtle))
                .into_any_element(),
            Some(line) => {
                let clear = self.explorer.clone();
                vstack()
                    .grow()
                    .align(Align::Center)
                    .gap(Space::S3)
                    .pad(Space::S6)
                    .child(text(Text::Caption, line).fg(Fg::Subtle))
                    .children(filtered.then(|| {
                        Button::new("explorer-empty-clear", Command::ClearFilters.info().name)
                            .size(ControlSize::Compact)
                            .on_click(move |_, window, cx| clear.update(cx, |e, cx| e.clear_filters(window, cx)))
                    }))
                    .into_any_element()
            }
            None => TreeTable::new("explorer", "Explorer", &self.explorer, &self.tree_scroll, Columns {
                first: if grouped_by_type { "Types" } else { "GDT files" }.into(),
                rest: vec![],
            })
            .row_height(if crate::persist::settings::snapshot(cx).explorer_compact { 24.0 } else { 30.0 })
            // Ctrl+C, X, V, Delete and Ctrl+← are bound in this context (AP-BRW-32).
            .key_context("Explorer")
            .on_event(move |event, window, cx| {
                if let Some(open) = explorer.update(cx, |e, cx| e.handle(event, cx)) {
                    bench.update(cx, |b, cx| b.open_from_explorer(open.0, open.1, window, cx));
                }
            })
            .into_any_element(),
        };
        // Top and bottom borders only: the editor card's left border is the line between them (the Explorer's own
        // would double it).
        Card::new()
            .borders(Borders::TopBottom)
            .grow()
            .child(vstack().pad(Space::S2).child(self.suggesting(search, suggestions, cx)))
            .children(crate::persist::settings::snapshot(cx).explorer_search_fields.then(|| search_fields(&self.explorer, cx)))
            .child(self.section_line(cx))
            .child(vstack().pad_x(Space::S3).children((!note.is_empty()).then(|| text(Text::Caption, note).fg(Fg::Subtle))).children(stock_extras))
            .children(facets)
            .child(tree)
    }

    /// The search box with its suggestions hanging under it.
    fn suggesting(
        &self,
        search: ChipSearchField,
        suggestions: Option<(suggest::Suggestions, usize)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picks = self.explorer.clone();
        let list = suggestions.map(|(s, selected)| {
            let pick: PickFn =
                Rc::new(move |i, window, cx| picks.update(cx, |e, cx| e.suggest_pick(i, window, cx)));
            suggest_view::popup(&s, selected, Anchor::Below, pick, cx)
        });
        suggest_view::hang(search, list)
    }

    /// What is listed (or how much of it, while anything filters) and the Filters, Group and ⋯ buttons (AP-BRW-09).
    fn section_line(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let e = self.explorer.read(cx);
        // The tree's own column header names the grouping; this line says how much is listed.
        let caption: SharedString = e.count_line.clone();
        let bench = cx.entity();
        let run = move |command: Command| {
            let bench = bench.clone();
            commands::item(command, move |c, window, cx| bench.update(cx, |b, cx| b.run(c, window, cx)))
        };
        let group = vec![
            run(Command::GroupByGdt).radio(e.grouping() == Grouping::Gdt),
            run(Command::GroupByType).radio(e.grouping() == Grouping::Type),
        ];
        let mut options = vec![
            run(Command::OpenAsTable),
            run(Command::Reveal),
            run(Command::SearchAssets),
            run(Command::CollapseAll),
            MenuEntry::Separator,
        ];
        options.extend(view_options(cx));
        options.extend([MenuEntry::Separator, run(Command::ToggleExplorer)]);
        let target = self.explorer.clone();
        let flyout = FlyoutButton::new("explorer-filters", "Filters")
            .icon(Icon::Filter)
            .tooltip("Filters: type, GDT, changed, off-default, problems")
            .active(e.has_filter())
            .width(FILTERS_WIDTH)
            .content(move |_, cx| filters_panel(&target, cx));
        hstack()
            .pad_x(Space::S3)
            .pad_y(Space::S1)
            .gap(Space::S1)
            .align(Align::Center)
            .child(div_grow(text(Text::Caption, caption).fg(Fg::Subtle).truncate()))
            .child(flyout)
            .child({
                // The search fields APE users expect, pinned under the box (issue #1); the setting remembers it.
                let on = crate::persist::settings::snapshot(cx).explorer_search_fields;
                IconButton::new("explorer-fields", Icon::PanelOpen, if on { "Hide the search fields" } else { "Show the search fields: Type, GDT, Property, Only" })
                    .size(ControlSize::Compact)
                    .kind(if on { ButtonKind::Secondary } else { ButtonKind::Ghost })
                    .on_click(move |_, _, cx| {
                        crate::persist::settings::set_explorer_option(|u| u.explorer_search_fields = !on, cx);
                    })
            })
            .child(MenuButton::new("explorer-group", "Group", group).size(ControlSize::Compact).accessible_name("Group by"))
            .child(MenuButton::new("explorer-options", "Explorer options", options).icon(Icon::More).size(ControlSize::Compact))
    }

    /// Type facets over a name search's results: "All 38 · weapon 3 · +4", one line (AP-BRW-23).
    fn facet_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let e = self.explorer.read(cx);
        if e.facets.is_empty() {
            return None;
        }
        // About seven px a character in the explorer's width, less the margins.
        let room = (((self.chrome.explorer_width as f32) - 40.0) / 7.0).max(12.0) as usize;
        let (shown, hidden) = query::fit_facets(&e.facets, room);
        // In line with the count above it, the chips apart and the row clear of the tree's header.
        let mut row = hstack().pad_x(Space::S3).pad_y(Space::S2).gap(Space::S2).align(Align::Center);
        for &i in &shown {
            let f = &e.facets[i];
            row = row.child(
                Button::new(("explorer-facet", i), f.label.clone())
                    .kind(if f.active { ButtonKind::Secondary } else { ButtonKind::Ghost })
                    .size(ControlSize::Compact)
                    .on_click({
                        let (target, facet) = (self.explorer.clone(), f.type_name.clone());
                        move |_, _, cx| target.update(cx, |e, cx| e.set_facet(facet.clone(), cx))
                    }),
            );
        }
        if hidden > 0 {
            let target = self.explorer.clone();
            let entries: Vec<MenuEntry> = e
                .facets
                .iter()
                .enumerate()
                .filter(|(i, _)| !shown.contains(i))
                .map(|(_, f)| {
                    let (target, name) = (target.clone(), f.type_name.clone());
                    MenuEntry::item(f.label.clone(), move |_, cx| {
                        target.update(cx, |e, cx| e.set_facet(name.clone(), cx));
                    })
                })
                .collect();
            row = row.child(MenuButton::new("explorer-facet-more", format!("+{hidden}"), entries).size(ControlSize::Compact).accessible_name("More types"));
        }
        Some(row.into_any_element())
    }

    /// Brings the Explorer into view: out of the Preview layout, and open if it was folded away. A filter set in a
    /// hidden pane is a change nobody sees.
    fn show_explorer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::preview::maximized(cx) {
            self.run(Command::MaximizePreview, window, cx);
        }
        if !self.chrome.explorer_visible {
            self.run(Command::ToggleExplorer, window, cx);
        }
    }

    /// Runs the Explorer's own commands; true when it was one (AP-CMD-45, AP-SHELL-38).
    pub(crate) fn run_explorer_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match command {
            Command::SearchAssets => {
                if self.document.is_none() {
                    return true;
                }
                self.show_explorer(window, cx);
                let bench = cx.entity();
                super::search_menu::open(&self.explorer, &bench, window, cx);
            }
            Command::ShowChangedAssets => {
                self.show_explorer(window, cx);
                self.explorer.update(cx, |e, cx| e.set_query("is:changed", window, cx));
            }
            Command::ShowProblemAssets => {
                // From a hidden Explorer it means "show me the problems", never "hide them".
                let was_hidden = !self.chrome.explorer_visible || crate::preview::maximized(cx);
                self.show_explorer(window, cx);
                self.explorer.update(cx, |e, cx| {
                    if was_hidden {
                        if !e.has_chip("is:problems") {
                            e.toggle_filter("is:problems", cx);
                        }
                    } else {
                        e.toggle_filter("is:problems", cx);
                    }
                });
            }
            Command::ClearFilters => {
                self.show_explorer(window, cx);
                self.explorer.update(cx, |e, cx| e.clear_filters(window, cx));
            }
            _ => return false,
        }
        true
    }
}

/// A child that takes the room the buttons leave.
fn div_grow(child: impl IntoElement) -> impl IntoElement {
    vstack().grow().child(child)
}

/// The Filters popover: Only pills, a box that narrows the lists, the type and GDT lists, Clear all filters (AP-BRW-25).
fn filters_panel(explorer: &Entity<Explorer>, cx: &mut App) -> AnyElement {
    let e = explorer.read(cx);
    let options = e.filter_options(cx);
    let typed = e.find.read(cx).value().to_string();
    let lines: Rc<Vec<Line>> = Rc::new(filters::lines(&options, &typed, &e.chips));
    let pill = |id: &'static str, label: &'static str, token: &'static str, intent: Intent| {
        let target = explorer.clone();
        FilterChip::new(id, label, intent)
            .active(e.has_chip(token))
            .on_toggle(move |_, cx| target.update(cx, |e, cx| e.toggle_filter(token, cx)))
    };
    let list_target = explorer.clone();
    let rows = lines.clone();
    let list = VirtualList::new("explorer-filter-list", lines.len(), &e.filter_scroll, move |range, _, _| {
        range.filter_map(|i| rows.get(i).map(|line| filter_line(i, line, &list_target))).collect()
    })
    .height(ListHeight::Short)
    .row_height(RowHeight::Single)
    .label("Types and GDTs");
    let clear = explorer.clone();
    vstack()
        .gap(Space::S2)
        .child(text(Text::Caption, "Only").fg(Fg::Subtle))
        .child(
            hstack()
                .gap(Space::S1)
                .child(pill("explorer-only-changed", "Changed", "is:changed", Intent::Caution))
                .child(pill("explorer-only-off-default", "Off-default", "is:off-default", Intent::Accent))
                .child(pill("explorer-only-problems", "Problems", "is:problems", Intent::Danger)),
        )
        .child(TextField::new(&e.find))
        .child(list)
        .children(e.has_filter().then(|| {
            Button::new("explorer-filters-clear", Command::ClearFilters.info().name)
                .kind(ButtonKind::Ghost)
                .size(ControlSize::Compact)
                .on_click(move |_, window, cx| clear.update(cx, |e, cx| e.clear_filters(window, cx)))
        }))
        .into_any_element()
}

/// One line of the popover's list: a heading, a note, or a type or GDT with a tick.
fn filter_line(index: usize, line: &Line, explorer: &Entity<Explorer>) -> AnyElement {
    match line {
        Line::Heading(name) => text(Text::Caption, *name).fg(Fg::Subtle).into_any_element(),
        Line::Note(note) => text(Text::Caption, note.clone()).fg(Fg::Subtle).into_any_element(),
        Line::Option { label, folder, count, token, on, .. } => {
            let target = explorer.clone();
            let token = token.clone();
            hstack()
                .gap(Space::S2)
                .pad_x(Space::S2)
                .align(Align::Center)
                .child(
                    Checkbox::new(("explorer-filter-option", index), label.clone(), *on).mono().on_toggle(move |_, _, cx| {
                        target.update(cx, |e, cx| e.toggle_filter(&token, cx));
                    }),
                )
                .child(div_grow(text(Text::Caption, folder.clone()).fg(Fg::Subtle).truncate()))
                .child(text(Text::Caption, query::group_thousands(*count)).fg(Fg::Subtle))
                .into_any_element()
        }
    }
}

/// The ⋯ menu's View options (issue #1): sort, type folders, what rows show, and density. Each is saved in ui.json and
/// the Explorer follows at once.
fn view_options(cx: &App) -> Vec<MenuEntry> {
    use crate::persist::settings::set_explorer_option;
    let s = crate::persist::settings::snapshot(cx);
    let by_name = s.explorer_sort != "File";
    let sort = vec![
        MenuEntry::item("Name, A→Z", |_, cx| set_explorer_option(|u| u.explorer_sort = "Name".to_owned(), cx)).radio(by_name),
        MenuEntry::item("Order in the GDT file", |_, cx| set_explorer_option(|u| u.explorer_sort = "File".to_owned(), cx)).radio(!by_name),
    ];
    let (names, stock, marks) = (s.explorer_gdt_names, s.explorer_stock_marks, s.explorer_scroll_marks);
    let show = vec![
        MenuEntry::item("GDT name beside results", move |_, cx| set_explorer_option(|u| u.explorer_gdt_names = !names, cx)).checked(names),
        MenuEntry::item("\"stock\" on assets that override stock", move |_, cx| set_explorer_option(|u| u.explorer_stock_marks = !stock, cx))
            .checked(stock),
        MenuEntry::item("Marks on the scrollbar", move |_, cx| set_explorer_option(|u| u.explorer_scroll_marks = !marks, cx)).checked(marks),
    ];
    let (folders, compact) = (s.explorer_type_folders, s.explorer_compact);
    vec![
        MenuEntry::submenu("Sort", sort),
        MenuEntry::item("Type folders inside GDTs", move |_, cx| set_explorer_option(|u| u.explorer_type_folders = !folders, cx)).checked(folders),
        MenuEntry::submenu("Show on rows", show),
        MenuEntry::item("Compact rows", move |_, cx| set_explorer_option(|u| u.explorer_compact = !compact, cx)).checked(compact),
    ]
}

/// The search fields pinned under the search box (issue #1), the four APE users know: Name is the box itself, then
/// Type and GDT (each opens the Filters list of every type and GDT, with its find box), Property (key, comparison,
/// value; Enter adds it) and Only. They write the same query as the box, so the two always agree.
fn search_fields(explorer: &Entity<Explorer>, cx: &mut App) -> AnyElement {
    let e = explorer.read(cx);
    let chosen = |kind: query::TokenKind| -> Vec<String> {
        e.chips.chips().iter().filter(|c| c.kind() == kind).map(|c| c.token.value.clone()).collect()
    };
    let summary = |picked: Vec<String>, none: &str| -> SharedString {
        match picked.as_slice() {
            [] => none.to_owned().into(),
            [one] => one.clone().into(),
            [one, rest @ ..] => format!("{one} +{}", rest.len()).into(),
        }
    };
    let list = |id: &'static str, label: SharedString, active: bool| {
        let target = explorer.clone();
        FlyoutButton::new(id, label)
            .active(active)
            .width(FILTERS_WIDTH)
            .content(move |_, cx| filters_panel(&target, cx))
    };
    let (types, gdts) = (chosen(query::TokenKind::Type), chosen(query::TokenKind::Gdt));
    let type_button = list("explorer-field-type", summary(types.clone(), "Any type"), !types.is_empty());
    let gdt_button = list("explorer-field-gdt", summary(gdts.clone(), "Any GDT"), !gdts.is_empty());
    let me = explorer.clone();
    let ops: Vec<MenuEntry> = super::search_menu::PROP_OPS
        .iter()
        .map(|&o| {
            let me = me.clone();
            MenuEntry::item(o, move |_, cx| me.update(cx, |e, cx| {
                e.prop_op = o;
                cx.notify();
            }))
            .radio(e.prop_op == o)
        })
        .collect();
    let pill = |id: &'static str, label: &'static str, token: &'static str, intent: Intent| {
        let target = explorer.clone();
        FilterChip::new(id, label, intent).active(e.has_chip(token)).on_toggle(move |_, cx| target.update(cx, |e, cx| e.toggle_filter(token, cx)))
    };
    let line = |name: &'static str, field: AnyElement| {
        hstack().gap(Space::S2).align(Align::Center).child(vstack().width(Width::Column72).child(text(Text::Caption, name).fg(Fg::Muted))).child(div_grow(field))
    };
    vstack()
        .pad_x(Space::S2)
        .pad_y(Space::S1)
        .gap(Space::S1_5)
        .child(line("Type", type_button.into_any_element()))
        .child(line("GDT", gdt_button.into_any_element()))
        .child(text(Text::Caption, "Property").fg(Fg::Muted))
        .child(
            hstack()
                .gap(Space::S1)
                .align(Align::Center)
                .child(div_grow(TextField::new(&e.prop_key).mono()))
                .child(MenuButton::new("explorer-field-op", e.prop_op, ops).size(ControlSize::Compact).accessible_name("Comparison"))
                .child(div_grow(TextField::new(&e.prop_value).mono())),
        )
        .child(text(Text::Caption, "Only").fg(Fg::Muted))
        .child(
            hstack()
                .gap(Space::S1)
                .wrap()
                .child(pill("explorer-field-changed", "Changed", "is:changed", Intent::Caution))
                .child(pill("explorer-field-off-default", "Off-default", "is:off-default", Intent::Accent))
                .child(pill("explorer-field-problems", "Problems", "is:problems", Intent::Danger)),
        )
        .into_any_element()
}
