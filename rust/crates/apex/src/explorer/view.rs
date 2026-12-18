//! The asset list and the Filters box under it, as the workbench draws them in the left column, and the commands that
//! act on them (AP-BRW-09, 16, 23, 25, 28; AP-CMD-45; AP-SHELL-38): the list's header (what groups it), the type
//! facets over a name's results, the tree or its empty line, then Filters: Name, Types, GDTs, Values, and Clear.

use std::rc::Rc;

use ap_model::query;
use titanium::actions::InputMoveDown;
use titanium::prelude::*;

use titanium::actions::gpui::{App, Window};

use super::filters::{self, Line, Row};
use super::{Explorer, Grouping};
use crate::chrome::layout;
use crate::commands::{self, Command};
use crate::workbench::{Install, Workbench};

/// A row's list, as wide as the left column is at its narrowest.
const LIST_WIDTH: f32 = 300.0;

impl Explorer {
    /// What the Types and GDTs lists offer, worked out once per change of the document.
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
    /// The left column under the Preview: the asset list (its header, the facets, the rows or what an empty result
    /// says), then the Filters box at its fixed height.
    pub(crate) fn render_explorer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let explorer = self.explorer.clone();
        let bench = cx.entity();
        let e = self.explorer.read(cx);
        let grouping = e.grouping();
        let note = e.note.clone();
        let empty = e.empty.clone();
        let filtered = e.has_filter();
        let loading = matches!(self.install, Install::Loading);
        let loading_line = e.loading_line();
        let facets = self.facet_row(cx);
        // The open asset with no row: a line that says why, with Show, and Back once it was shown (explorer/hidden.rs).
        let hidden = (!loading).then(|| self.hidden_strip(cx)).flatten();
        // ── Stock (stock/): the cards over the list while a name is searched ──
        let stock_cards = crate::stock::explorer::cards(&self.explorer, cx);
        // The rows wait for the whole install: GDTs arrive in waves, and a list that filled as they came would move
        // under the pointer. The room is the same either way, so nothing around the list moves when they land.
        let tree: AnyElement = match empty {
            _ if loading => vstack()
                .grow()
                .align(Align::Center)
                .pad(Space::S6)
                .children(loading_line.map(|line| text(Text::Caption, line).fg(Fg::Subtle)))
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
            // One column, and the pane header already names the grouping: no column header to repeat it.
            None => TreeTable::new("explorer", "Assets", &self.explorer, &self.tree_scroll, Columns { first: grouping_label(grouping).into(), rest: vec![] })
            .headerless()
            .row_height(tree_row_height(cx))
            // Ctrl+C, X, V, Delete and Ctrl+← are bound in this context (AP-BRW-32).
            .key_context("Explorer")
            .on_event(move |event, window, cx| {
                if let Some(open) = explorer.update(cx, |e, cx| e.handle(event, cx)) {
                    bench.update(cx, |b, cx| b.open_from_explorer(open.0, open.1, window, cx));
                }
            })
            .into_any_element(),
        };
        // A framed card of its own: the work area's gutter parts it from the editor's card, so each draws all four
        // borders. The header sits on the card's surface (a raised strip would square off the card's top corners).
        Card::new()
            .grow()
            .child(self.list_header(cx))
            .child(divider())
            .child(vstack().pad_x(Space::S3).children((!note.is_empty()).then(|| text(Text::Caption, note).fg(Fg::Subtle))).children(stock_cards))
            .children(facets)
            .children(hidden)
            .child(tree)
            .child(divider())
            .child(self.filters_box(cx))
    }

    /// "Assets", its shown/total count beside it, and how the list is grouped (AP-BRW-09): the menu button names the
    /// grouping in force, so the header says it once and the tree under it needs no heading of its own to say it again.
    fn list_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let e = self.explorer.read(cx);
        let loading = matches!(self.install, Install::Loading);
        let (listed, total) = e.counts();
        let count = crate::chrome::status::count_text(listed, total, loading, e.searching());
        let bench = cx.entity();
        let run = move |command: Command| {
            let bench = bench.clone();
            commands::item(command, move |c, window, cx| bench.update(cx, |b, cx| b.run(c, window, cx)))
        };
        let group = vec![
            run(Command::GroupByGdt).radio(e.grouping() == Grouping::Gdt),
            run(Command::GroupByType).radio(e.grouping() == Grouping::Type),
        ];
        let menu = MenuButton::new("explorer-group", grouping_label(e.grouping()), group).size(ControlSize::Compact).accessible_name("Group by");
        pane_header()
            .gap(Space::S2)
            .child(text(Text::BodyStrong, "Assets"))
            .child(
                div_grow(
                    text(Text::MonoSmall, count)
                        .fg(Fg::Subtle)
                        .truncate()
                        .tooltip("Assets the list shows, of all the assets in the loaded GDTs"),
                ),
            )
            .child(menu)
    }

    /// The open asset's line over the tree when the list hides it ("wpn_ar · zm_weapons is hidden by the filters",
    /// Show), or once Show changed the list ("Showing wpn_ar · zm_weapons", Back). Nothing otherwise. One compact line,
    /// so the tree under it moves by one row's height at most.
    fn hidden_strip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use super::hidden::{self, Hidden};
        let e = self.explorer.read(cx);
        let hidden_now = e.hidden_active(cx);
        let can_back = e.can_go_back();
        let active = self.tabs.active_id();
        let (line, why): (String, Option<Hidden>) = match (hidden_now, active) {
            (Some((id, why)), _) => {
                let (name, gdt) = e.name_and_gdt(id, cx)?;
                (hidden::hidden_line(&name, &gdt, why), Some(why))
            }
            (None, Some(id)) if can_back => {
                let (name, gdt) = e.name_and_gdt(id, cx)?;
                (hidden::shown_line(&name, &gdt), None)
            }
            (None, None) if can_back => ("The list changed to show an asset".to_owned(), None),
            _ => return None,
        };
        let bench = cx.entity();
        let mut row = hstack()
            .pad_x(Space::S3)
            .pad_y(Space::S1)
            .gap(Space::S2)
            .align(Align::Center)
            .child(div_grow(text(Text::Caption, line).fg(Fg::Muted).truncate()));
        if let Some(why) = why {
            let show = bench.clone();
            row = row.child(
                Button::new("explorer-show-active", "Show")
                    .kind(ButtonKind::Secondary)
                    .size(ControlSize::Compact)
                    .icon(Icon::Eye)
                    .tooltip(hidden::show_tip(why))
                    .on_click(move |_, window, cx| show.update(cx, |b, cx| b.show_active_in_tree(window, cx))),
            );
        }
        if can_back {
            row = row.child(
                Button::new("explorer-back", "Back")
                    .kind(ButtonKind::Ghost)
                    .size(ControlSize::Compact)
                    .icon(Icon::ArrowLeft)
                    .tooltip(hidden::BACK_TIP)
                    .on_click(move |_, window, cx| bench.update(cx, |b, cx| b.explorer_back(window, cx))),
            );
        }
        Some(row.into_any_element())
    }

    /// Show: the open asset's row comes into the list and is scrolled to; the list as it was is kept for Back.
    pub(crate) fn show_active_in_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.tabs.active_id() else { return };
        let top = self.tree_top_row(cx);
        if let Some(row) = self.explorer.update(cx, |e, cx| e.show_hidden(id, top, window, cx)) {
            self.tree_scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// The row at the top of the asset list now: how far it is scrolled, in rows (every row is one height).
    pub(crate) fn tree_top_row(&self, cx: &App) -> usize {
        let scrolled = -f32::from(self.tree_scroll.0.borrow().base_handle.offset().y);
        top_row(scrolled, tree_row_height(cx))
    }

    /// Back: the filters, open groups, facet and the row at the top from before Show.
    pub(crate) fn explorer_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(top) = self.explorer.update(cx, |e, cx| e.go_back(window, cx)) {
            self.tree_scroll.scroll_to_item_strict(top, ScrollStrategy::Top);
        }
        cx.notify();
    }

    /// Ctrl+Enter in the palette: its asset query becomes the Explorer's filter, so the search goes on there.
    pub(crate) fn keep_search_in_explorer(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show_explorer(window, cx);
        self.explorer.update(cx, |e, cx| e.set_query(text, window, cx));
    }

    /// Type facets over a name's results: "All 38 · weapon 3 · +4", one line (AP-BRW-23).
    fn facet_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let e = self.explorer.read(cx);
        if e.facets.is_empty() {
            return None;
        }
        // About seven px a character in the column's width, less the margins.
        let room = (((self.chrome.explorer_width as f32) - 40.0) / 7.0).max(12.0) as usize;
        let (shown, hidden) = query::fit_facets(&e.facets, room);
        // The chips apart and the row clear of the tree's first row.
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

    /// The Filters box (AP-BRW-25), APE's four rows: each a checkbox that switches the row on or off, its box, and
    /// for Types, GDTs and Values a list that writes the box. Under them, where a name is searched (the install's
    /// assets, the stock library's, or both). Its height is fixed, so the list above is the same height whatever
    /// the box holds.
    fn filters_box(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filter_rows: Vec<AnyElement> = Row::ALL.into_iter().map(|row| self.filter_row(row, cx).into_any_element()).collect();
        let e = self.explorer.read(cx);
        let clear = self.explorer.clone();
        let clear_button = Button::new("filters-clear", "Clear").kind(ButtonKind::Ghost).size(ControlSize::Compact).tooltip(Command::ClearFilters.info().name);
        let clear_button = if e.has_filter() {
            clear_button.on_click(move |_, window, cx| clear.update(cx, |e, cx| e.clear_filters(window, cx)))
        } else {
            clear_button.disabled("No filter is set")
        };
        // A filter set from elsewhere (Show changed assets) has no row: the header names it, and a click drops it.
        let only = e.only.iter().enumerate().map(|(i, raw)| {
            let (target, raw) = (self.explorer.clone(), raw.clone());
            Button::new(("filters-only", i), filters::only_label(&raw))
                .kind(ButtonKind::Secondary)
                .size(ControlSize::Compact)
                .tooltip("Remove this filter")
                .on_click(move |_, _, cx| target.update(cx, |e, cx| e.toggle_filter(&raw, cx)))
        });
        // ── Stock (stock/): where a name is searched, shown inline in the header only while active ──
        let source = crate::stock::explorer::source_filter(&self.explorer, cx);
        let header = pane_header()
            .gap(Space::S2)
            .child(text(Text::BodyStrong, "Filters"))
            .children(only)
            .child(spacer())
            .children(source)
            .child(clear_button);
        // The rows sit in a recess under the header, so the Filters read as a tray below the list, not more of it.
        let rows = panel(Surface::Base).grow().pad_x(Space::S3).pad_y(Space::S2).gap(Space::S1).children(filter_rows);
        let into_list = self.explorer.clone();
        let focus = e.filters_focus.clone();
        // ↓ from a box moves into the list, on the first asset. The card is the fixed-height part of the column, so the
        // key scope goes inside it: a scope takes the room it is offered, and outside the card it would share the list's.
        Card::new().flat().height(layout::FILTERS_HEIGHT).child(
            key_scope("ExplorerFilters", &focus)
                .on_action(move |_: &InputMoveDown, window, cx| into_list.update(cx, |e, cx| e.step_into_list(window, cx)))
                .child(header)
                .child(divider())
                .child(rows),
        )
    }

    /// One row of the Filters box.
    fn filter_row(&self, row: Row, cx: &mut Context<Self>) -> impl IntoElement {
        let e = self.explorer.read(cx);
        let on = e.rows_on[row.index()];
        let toggle = self.explorer.clone();
        let check = Checkbox::new(("filter-on", row.index()), row.label(), on)
            .dimmed(!on)
            .tooltip(if on { "Switch this filter off; its text is kept" } else { "Switch this filter on" })
            .on_toggle(move |now, _, cx| toggle.update(cx, |e, cx| e.set_row_on(row, now, cx)));
        // A row that is off keeps its text but recedes, so the filters in force stand out at a glance. Typing in it
        // still switches it on (`Explorer::on_typed`), and the box is the same size either way.
        let field = TextField::new(e.row_input(row)).accessible_name(format!("{} filter", row.label())).fg(row_fg(on)).dimmed(!on);
        let field = if row == Row::Name { field } else { field.mono() };
        let target = self.explorer.clone();
        let list: Option<AnyElement> = match row {
            Row::Name => None,
            Row::Types | Row::Gdts => FlyoutButton::new(("filter-list", row.index()), if row == Row::Types { "Choose types" } else { "Choose GDTs" })
                .icon(Icon::ChevronDown)
                .width(LIST_WIDTH)
                .content(move |_, cx| names_panel(&target, row, cx))
                .into_any_element()
                .into(),
            Row::Values => FlyoutButton::new(("filter-list", row.index()), "Add a value to match")
                .icon(Icon::ChevronDown)
                .width(LIST_WIDTH)
                .content(move |_, cx| values_panel(&target, cx))
                .into_any_element()
                .into(),
        };
        // A combo box: the list's trigger sits inside the box's right edge behind a hairline, so box and trigger read
        // as one control. Name has no list, so its box is the plain box: the four boxes share their left edge, their
        // right edge and their height.
        let field = match list {
            Some(list) => field.trailing(list),
            None => field,
        };
        // A filter in force carries an accent edge in the tray's margin, so the ones that are on read at a glance.
        hstack()
            .gap(Space::S1)
            .align(Align::Center)
            .accent_edge(on)
            .child(vstack().width(Width::Column96).child(check))
            .child(div_grow(field))
    }

    /// Brings the asset list and the Filters into view: out of the Preview layout. A filter set in a hidden pane is
    /// a change nobody sees.
    fn show_explorer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::preview::maximized(cx) {
            self.run(Command::MaximizePreview, window, cx);
        }
    }

    /// Runs the list's and the Filters' own commands; true when it was one (AP-CMD-45, AP-SHELL-38).
    pub(crate) fn run_explorer_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match command {
            // Ctrl+Shift+F: the keyboard goes to the Name filter.
            Command::SearchAssets => {
                if self.document.is_none() {
                    return true;
                }
                self.show_explorer(window, cx);
                self.focus_explorer(window, cx);
            }
            Command::ShowChangedAssets => {
                self.show_explorer(window, cx);
                self.explorer.update(cx, |e, cx| e.set_query("is:changed", window, cx));
            }
            // The open asset's selected property, as the one thing the Filters box asks for.
            Command::FindByValue => {
                let Some((key, value)) = self.active_editor().and_then(|e| e.read(cx).selected_value()) else { return true };
                self.show_explorer(window, cx);
                self.explorer.update(cx, |e, cx| e.find_value(&key, &value, window, cx));
            }
            Command::ShowProblemAssets => {
                // From the Preview layout it means "show me the problems", never "hide them".
                let was_hidden = crate::preview::maximized(cx);
                self.show_explorer(window, cx);
                self.explorer.update(cx, |e, cx| {
                    if !was_hidden || !e.has_chip("is:problems") {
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

/// The asset list's row height: compact or not (Settings).
fn tree_row_height(cx: &App) -> f32 {
    if crate::persist::settings::snapshot(cx).explorer_compact { 24.0 } else { 30.0 }
}

/// The row a list scrolled `scrolled` px down shows at its top.
fn top_row(scrolled: f32, row_height: f32) -> usize {
    if !scrolled.is_finite() || scrolled <= 0.0 || row_height <= 0.0 {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a whole, non-negative row count")]
    let row = (scrolled / row_height).floor() as usize;
    row
}

/// What the Group menu button says: the grouping in force (AP-BRW-09).
fn grouping_label(grouping: Grouping) -> &'static str {
    match grouping {
        Grouping::Gdt => "GDT files",
        Grouping::Type => "By type",
    }
}

/// A Filters row's text: full strength while the row is on, receding while it is off (its text is kept).
fn row_fg(on: bool) -> Fg {
    if on { Fg::Default } else { Fg::Subtle }
}

/// A child that takes the room the others leave.
fn div_grow(child: impl IntoElement) -> impl IntoElement {
    vstack().grow().child(child)
}

/// The Types or GDTs list: a box that narrows it, then every type (or GDT) by name with a tick while the row's box
/// names it.
fn names_panel(explorer: &Entity<Explorer>, row: Row, cx: &mut App) -> AnyElement {
    let e = explorer.read(cx);
    let options = e.filter_options(cx);
    let typed = e.find.read(cx).value().to_string();
    let box_text = e.row_input(row).read(cx).value().to_string();
    let lines: Rc<Vec<Line>> = Rc::new(match row {
        Row::Types => filters::type_lines(&options, &typed, &box_text),
        _ => filters::gdt_lines(&options, &typed, &box_text),
    });
    let (target, rows) = (explorer.clone(), lines.clone());
    let list = VirtualList::new(("filter-names", row.index()), lines.len(), &e.filter_scroll, move |range, _, _| {
        range.filter_map(|i| rows.get(i).map(|line| name_line(i, row, line, &target))).collect()
    })
    .height(ListHeight::Short)
    .row_height(RowHeight::Single)
    .label(if row == Row::Types { "Types" } else { "GDTs" });
    vstack().gap(Space::S2).child(TextField::new(&e.find)).child(list).into_any_element()
}

/// One line of a list: a type or GDT with a tick, or a note.
fn name_line(index: usize, row: Row, line: &Line, explorer: &Entity<Explorer>) -> AnyElement {
    match line {
        Line::Note(note) => text(Text::Caption, note.clone()).fg(Fg::Subtle).into_any_element(),
        Line::Option { label, folder, tip, count, item, on } => {
            let (target, item) = (explorer.clone(), item.clone());
            hstack()
                .gap(Space::S2)
                .pad_x(Space::S2)
                .align(Align::Center)
                .child(Checkbox::new(("filter-name", index), label.clone(), *on).mono().tooltip(tip.clone()).on_toggle(move |_, window, cx| {
                    target.update(cx, |e, cx| e.toggle_item(row, &item, window, cx));
                }))
                .child(div_grow(text(Text::Caption, folder.clone()).fg(Fg::Subtle).truncate()))
                .child(text(Text::Caption, query::group_thousands(*count)).fg(Fg::Subtle))
                .into_any_element()
        }
    }
}

/// The Values list: the conditions the box holds, each with a way to take it out, then a key, a comparison and a
/// value to add one (Enter in either box adds it).
fn values_panel(explorer: &Entity<Explorer>, cx: &mut App) -> AnyElement {
    let e = explorer.read(cx);
    let conditions = filters::conditions(&e.values_input.read(cx).value());
    let mut list = vstack().gap(Space::S1);
    for (i, condition) in conditions.iter().enumerate() {
        let target = explorer.clone();
        list = list.child(
            hstack()
                .gap(Space::S2)
                .align(Align::Center)
                .child(div_grow(text(Text::Mono, condition.clone()).truncate()))
                .child(IconButton::new(("filter-value-remove", i), Icon::Close, format!("Remove {condition}")).size(ControlSize::Compact).on_click(
                    move |_, window, cx| {
                        target.update(cx, |e, cx| {
                            let text = filters::remove_condition(&e.values_input.read(cx).value(), i);
                            e.set_row_text(Row::Values, &text, window, cx);
                        });
                    },
                )),
        );
    }
    let me = explorer.clone();
    let ops: Vec<MenuEntry> = filters::PROP_OPS
        .iter()
        .map(|&o| {
            let me = me.clone();
            MenuEntry::item(o, move |_, cx| {
                me.update(cx, |e, cx| {
                    e.prop_op = o;
                    cx.notify();
                })
            })
            .radio(e.prop_op == o)
        })
        .collect();
    let add = explorer.clone();
    vstack()
        .gap(Space::S2)
        .children((!conditions.is_empty()).then_some(list))
        .child(text(Text::Caption, "Key, comparison, value").fg(Fg::Muted))
        .child(
            hstack()
                .gap(Space::S1)
                .align(Align::Center)
                .child(div_grow(TextField::new(&e.prop_key).mono()))
                .child(MenuButton::new("filter-value-op", e.prop_op, ops).size(ControlSize::Compact).accessible_name("Comparison"))
                .child(div_grow(TextField::new(&e.prop_value).mono())),
        )
        .child(hstack().child(spacer()).child(
            Button::new("filter-value-add", "Add").size(ControlSize::Compact).on_click(move |_, window, cx| add.update(cx, |e, cx| e.commit_prop_fields(window, cx))),
        ))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_brw_10_back_keeps_the_row_at_the_top_from_the_scroll_offset() {
        assert_eq!(top_row(0.0, 30.0), 0);
        assert_eq!(top_row(89.0, 30.0), 2, "a row partly scrolled off is still the top one");
        assert_eq!(top_row(90.0, 30.0), 3);
        assert_eq!(top_row(48.0, 24.0), 2);
        assert_eq!(top_row(-5.0, 30.0), 0, "an overscroll bounce");
        assert_eq!(top_row(f32::NAN, 30.0), 0);
    }

    #[test]
    fn ap_brw_09_the_group_button_names_the_grouping_in_force() {
        assert_eq!(grouping_label(Grouping::Gdt), "GDT files");
        assert_eq!(grouping_label(Grouping::Type), "By type");
    }

    #[test]
    fn ap_brw_25_a_row_that_is_off_recedes_and_one_that_is_on_reads_at_full_strength() {
        assert_eq!(row_fg(true), Fg::Default);
        assert_eq!(row_fg(false), Fg::Subtle);
    }
}
