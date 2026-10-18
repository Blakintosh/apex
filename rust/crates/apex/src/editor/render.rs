//! Drawing the editor: the header (AP-EDT-08, -41), the view tabs and filter (AP-EDT-18, -20), the section rail
//! (AP-EDT-23), the form's lines (AP-EDT-15..17, AP-PROP-29, -40..42) and the key matrix (AP-MTX).

use ap_gdf::{PropertyDef, PropertyKind};
use titanium::actions::{Focusable as _, InputEscape, InputMoveDown, InputMoveUp, InputRedo, InputUndo};
use titanium::notes::RowSplitter;
use titanium::prelude::*;

use super::form::{self, Counts, Line, View};
use super::widgets::Widget;
use super::{AssetEditor, EditorEvent};
use crate::chrome::layout::{self, Right};
use crate::commands::{self, Command};

/// The filter box's widest and narrowest, and the gap beside the tabs.
const FILTER_MAX: f32 = 220.;
const FILTER_MIN: f32 = 140.;
const FILTER_GAP: f32 = 8.;

/// `<gdt>  /  <type>`, the header's breadcrumb (AP-EDT-08).
pub(super) fn crumb_text(gdt: &str, kind: &str) -> String {
    format!("{gdt}  /  {kind}")
}

/// What follows a parent the loaded GDTs don't hold.
pub(super) const MISSING_PARENT: &str = ", which isn't in any loaded GDT";

pub(super) fn overrides_text(n: usize) -> String {
    format!("{n} {}", if n == 1 { "override" } else { "overrides" })
}

/// The header's mark of a tab opened by following a reference (AP-EDT-09).
pub(super) fn opened_from_text(from: &str) -> String {
    format!("· opened from {from}")
}

/// What the header menu's greying depends on (AP-EDT-41).
#[derive(Clone, Debug, Default)]
pub(super) struct MenuFacts {
    pub changes: usize,
    pub parent_loaded: bool,
    pub weapon: bool,
    /// The GDT is a file Apex read (a path and a stamp).
    pub gdt_read: bool,
    pub pinned: bool,
}

/// Why a header menu item can't run, in the words the command palette uses; `None` when it can.
pub(super) fn header_reason(command: Command, f: &MenuFacts) -> Option<&'static str> {
    match command {
        Command::GoToParent => (!f.parent_loaded).then_some("No parent to open"),
        Command::Underive => (!f.parent_loaded).then_some("Not derived from an asset that is loaded"),
        Command::ChangeWeaponClass => (!f.weapon).then_some("Only a weapon has a class"),
        Command::UndoAllChanges => (f.changes == 0).then_some("Nothing changed on this asset"),
        Command::RestorePrevious => (!f.gdt_read).then_some("This GDT is not a file Apex read"),
        _ => None,
    }
}

impl AssetEditor {
    fn menu_facts(&self, cx: &App) -> MenuFacts {
        let doc = self.document.read(cx);
        let store = &doc.store;
        let rec = store.record(self.id);
        let gdt = store.gdt(rec.gdt());
        MenuFacts {
            changes: store.change_count(self.id),
            
            parent_loaded: rec.parent().is_some_and(|p| store.find_typed(rec.type_name(), p).is_some()),
            weapon: ap_model::store::is_weapon_type(rec.type_name())
                && !rec.type_name().eq_ignore_ascii_case(ap_model::store::UNKNOWN_TYPE),
            gdt_read: gdt.path().is_some() && gdt.stamp().is_some(),
            pinned: doc.nav.is_pinned(rec.name()),
        }
    }

    pub(super) fn header_element(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let crumb = match &self.stock {
            Some(panel) => format!("Stock  /  {}  /  {}", panel.zone_file, panel.kind),
            None => crumb_text(&self.header.gdt, &self.header.kind),
        };
        for (input, want) in [(&self.name_input, self.header.name.to_string()), (&self.crumb_input, crumb)] {
            if input.read(cx).value().as_ref() != want {
                input.update(cx, |i, cx| i.set_value(want, window, cx));
            }
        }
        match &self.stock {
            Some(panel) => self.stock_header(panel, cx),
            None => self.normal_header(cx).into_any_element(),
        }
    }

    /// The asset's name in the Title style and the breadcrumb in Caption, both selectable text: a drag or double
    /// click selects, Ctrl+C copies. No tooltip: the name says it.
    #[allow(clippy::disallowed_methods, reason = "stopgap: the kit has no selectable text in the Title style; this moves into it")]
    fn header_texts(&self, cx: &App) -> (AnyElement, AnyElement) {
        use titanium::actions::gpui::{FontWeight, Styled as _, component::input::Input, px};
        let selectable = |state: &Entity<TextInput>, style: Text, weight: FontWeight, fg: Fg, name: &'static str| {
            Input::new(state)
                .readonly(true)
                .appearance(false)
                .aria_label(name)
                .h(px(style.line_px() + 6.))
                .text_size(px(style.size_px()))
                .font_weight(weight)
                .line_height(px(style.line_px()))
                .font_family(style.family())
                .text_color(Theme::get(cx).palette.fg(fg).hsla())
                .into_any_element()
        };
        let name = selectable(&self.name_input, Text::Title, FontWeight::SEMIBOLD, Fg::Default, "Asset name");
        let crumb = selectable(&self.crumb_input, Text::Caption, FontWeight::NORMAL, Fg::Muted, "Where this asset is");
        (crumb, name)
    }

    // ── Stock (stock/): a shipped asset's header. Crumbs say where the game ships it, the info line how widely, the
    // banner what to do about it, and the one way forward is a button: Use in map when Dragon carries stock assets
    // here, Create local copy otherwise (AP-LIB-10). ──
    fn stock_header(&self, panel: &crate::stock::panel::StockPanel, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let button = |id: &'static str, label: &'static str, kind: ButtonKind, command: Command| {
            let this = this.clone();
            Button::new(id, label)
                .tooltip(command.tip())
                .kind(kind)
                .size(ControlSize::Compact)
                .on_click(move |_, _, cx| this.update(cx, |_, cx| cx.emit(EditorEvent::Run(command))))
        };
        let copy_kind = if panel.use_ok { ButtonKind::Secondary } else { ButtonKind::Primary };
        let mut actions = hstack().gap(Space::S2).align(Align::Center);
        if panel.use_ok {
            actions = actions.child(button("use-in-map", "Use in map…", ButtonKind::Primary, Command::UseInMap));
        }
        actions = actions.child(button("create-local-copy", "Create local copy…", copy_kind, Command::CreateLocalCopy));
        let (crumb, name) = self.header_texts(cx);
        let banner = (!panel.banner.is_empty()).then(|| {
            hstack()
                .gap(Space::S3)
                .align(Align::Center)
                .pad(Space::S3)
                .radius(Radius::Md)
                .border(Border::Default)
                .child(Glyph::new(Icon::Info, None, ""))
                .child(vstack().grow().child(text(Text::Body, panel.banner.clone()).fg(Fg::Muted)))
        });
        vstack()
            .gap(Space::S1)
            .pad_x(Space::S5)
            .pad_y(Space::S3)
            .child(crumb)
            .child(
                hstack()
                    .gap(Space::S2)
                    .align(Align::Center)
                    .child(vstack().grow().child(name))
                    .child(Badge::new("Read-only"))
                    .child(spacer())
                    .child(actions),
            )
            .child(text(Text::Body, panel.info.clone()).fg(Fg::Muted).truncate().tooltip(panel.info.clone()))
            .children(banner)
            .children((!panel.use_note.is_empty()).then(|| {
                text(Text::Caption, panel.use_note.clone()).fg(Fg::Subtle).truncate().tooltip(panel.use_note.clone())
            }))
            .into_any_element()
    }

    fn normal_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let run = move |c: Command| {
            let this = this.clone();
            commands::item(c, move |c, _, cx| this.update(cx, |_, cx| cx.emit(EditorEvent::Run(c))))
        };
        let facts = self.menu_facts(cx);
        let run = |c: Command| run(c).disabled(header_reason(c, &facts));
        let more = vec![
            run(Command::Rename),
            run(Command::Duplicate),
            run(Command::DuplicateTo),
            run(Command::MoveTo),
            run(Command::Derive),
            run(Command::Underive),
            run(Command::ChangeWeaponClass),
            MenuEntry::Separator,
            run(Command::GoToParent),
            run(Command::CopyName),
            run(Command::Pin).checked(facts.pinned),
            run(Command::Reveal),
            MenuEntry::Separator,
            run(Command::UndoAllChanges),
            run(Command::RestorePrevious),
            run(Command::Delete),
        ];
        let this = cx.entity();
        let compare = Button::new("compare", "Compare")
            .tooltip(Command::Compare.tip())
            .size(ControlSize::Compact)
            .on_click(move |_, _, cx| this.update(cx, |_, cx| cx.emit(EditorEvent::Run(Command::Compare))));
        let (crumb, name) = self.header_texts(cx);
        vstack()
            .gap(Space::S1)
            .pad_x(Space::S5)
            .pad_y(Space::S3)
            .child(crumb)
            .child(
                hstack()
                    .gap(Space::S2)
                    .align(Align::Center)
                    .child(vstack().grow().child(name))
                    .child(compare)
                    .child(MenuButton::new("more", "More actions", more).icon(Icon::More)),
            )
            .child(self.based_on(cx))
    }

    /// "Based on {parent} · N overrides", "No parent", or the parent with ", which isn't in any loaded GDT".
    fn based_on(&self, cx: &mut Context<Self>) -> AnyElement {
        let h = &self.header;
        let opened = self.opened_from.clone().map(|from| {
            text(Text::Body, opened_from_text(&from)).fg(Fg::Subtle).truncate().tooltip(format!("Opened from {from}"))
        });
        let Some(parent) = h.parent.clone() else {
            return hstack()
                .gap(Space::S1)
                .align(Align::Center)
                .child(text(Text::Body, "No parent").fg(Fg::Subtle))
                .children(opened)
                .into_any_element();
        };
        let mut line = hstack().gap(Space::S1).align(Align::Center).child(text(Text::Body, "Based on").fg(Fg::Muted));
        if h.parent_missing {
            line = line
                .child(text(Text::Mono, parent))
                .child(text(Text::Body, MISSING_PARENT).intent(Intent::Danger));
        } else {
            let this = cx.entity();
            line = line.child(
                Button::new("parent", parent.clone())
                    .kind(ButtonKind::Link)
                    .size(ControlSize::Compact)
                    .tooltip(format!("Open {parent}"))
                    .on_click(move |_, _, cx| this.update(cx, |e, cx| e.open_parent(cx))),
            );
        }
        let n = self.counts.overrides;
        line.child(text(Text::Body, "·").fg(Fg::Subtle))
            .child(text(Text::Body, overrides_text(n)).fg(Fg::Muted))
            .children(opened)
            .into_any_element()
    }

    /// The view tabs with their counts, the filter, and Add property in the Set view. The filter box gives way first:
    /// from 220 px down to 140, then it folds to a ⌕ button that opens it across the row (AP-EDT-20).
    fn toolbar(&self, piece: &WeakEntity<super::views::PieceView>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let views: Vec<View> =
            View::ALL.into_iter().filter(|v| *v != View::Overrides || self.header.parent.is_some()).collect();
        let labels = views
            .iter()
            .map(|v| SharedString::from(format!("{}  {}", v.name(), Counts::of(*v, &self.counts))))
            .collect();
        let selected = views.iter().position(|v| *v == self.view).unwrap_or(0);
        let this = cx.entity();
        let tabs = Segmented::new("views", "Show", labels, selected).compact().on_pick(move |i, _, cx| {
            if let Some(view) = views.get(i).copied() {
                this.update(cx, |e, cx| e.set_view(view, cx));
            }
        });
        let add = (self.view == View::Set && self.stock.is_none()).then(|| {
            let this = cx.entity();
            Button::new("add-property", "Add property")
                .icon(Icon::Plus)
                .size(ControlSize::Compact)
                .kind(ButtonKind::Ghost)
                .on_click(move |_, window, cx| super::picker::open(this.clone(), window, cx))
        });
        // A relayout redraws the header's own view: nothing else reads the widths.
        let relayout = {
            let piece = piece.clone();
            move |_: &mut Window, cx: &mut App| {
                piece.update(cx, |_, cx| cx.notify()).ok();
            }
        };
        let row = self.row_w.get();
        let room = row - self.tabs_w.get() - FILTER_GAP;
        let folded = row > 0. && room < FILTER_MIN;
        let inner = if folded && self.filter_open {
            // Open across the row, over the tabs, until it is empty and loses the keyboard.
            hstack().grow().child(SearchField::new(&self.filter).shortcut("Ctrl F").width_px(row)).into_any_element()
        } else {
            let tabs = measured(&self.tabs_w, hstack().gap(Space::S2).align(Align::Center).child(tabs).children(add))
                .on_change(relayout);
            let filter = if folded {
                let this = cx.entity();
                let tip = if self.query.is_empty() {
                    "Filter properties (Ctrl F)".to_owned()
                } else {
                    format!("Filtering by “{}” (Ctrl F to change it)", self.filter.read(cx).value())
                };
                let button = IconButton::new("filter-fold", Icon::Search, tip)
                    .size(ControlSize::Compact)
                    .on_click(move |_, window, cx| this.update(cx, |e, cx| e.open_filter(window, cx)));
                hstack()
                    .gap(Space::S1)
                    .align(Align::Center)
                    .child(button)
                    .children((!self.query.is_empty()).then(|| Dot::new("filtering", Intent::Caution, "A filter applies")))
                    .into_any_element()
            } else {
                SearchField::new(&self.filter)
                    .shortcut("Ctrl F")
                    .width_px(if row > 0. { room.clamp(FILTER_MIN, FILTER_MAX) } else { FILTER_MAX })
                    .into_any_element()
            };
            hstack().grow().align(Align::Center).child(tabs).child(spacer()).child(filter).into_any_element()
        };
        hstack()
            .gap(Space::S2)
            .pad_x(Space::S5)
            .pad_y(Space::S2)
            .align(Align::Center)
            .child(measured(&self.row_w, inner).fill().on_change({
                let piece = piece.clone();
                move |_, cx| {
                    piece.update(cx, |_, cx| cx.notify()).ok();
                }
            }))
    }

    /// The header and the toolbar, drawn by the header's view (views.rs).
    pub(super) fn header_piece(&self, piece: WeakEntity<super::views::PieceView>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let header = self.header_element(window, cx);
        let toolbar = self.toolbar(&piece, cx);
        vstack().child(header).child(toolbar).into_any_element()
    }

    /// The section rail and the form, drawn by the form's cached view (views.rs). A scroll of the form notifies that
    /// view, so the rail's current section follows it.
    pub(super) fn form_piece(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rail = self.rail(cx);
        let form = self.form_element(cx);
        hstack().fill().child(rail).child(vstack().grow().child(form)).into_any_element()
    }

    /// The section rail (AP-EDT-23): the sections the deffile shows something in for the asset now (a row, or a button
    /// group), an extension's first; marked where they have changes or problems, the one in view marked current. A
    /// section the view or filter empties stays, quieter. Picking one scrolls its heading to the top and opens it if
    /// it is folded. (0.4.4 lists no "All" entry: its "All" is never shown in the rail.)
    fn rail(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut rail = vstack().gap(Space::S0_5).pad(Space::S2).width(Width::FieldShort).scroll("rail");
        let shown: std::collections::HashSet<usize> =
            self.lines.iter().filter_map(|l| if let Line::Section(s) = l { Some(*s) } else { None }).collect();
        let buttons: Vec<usize> = self.groups.iter().map(|g| g.section).collect();
        let current = form::current_section(&self.lines, self.list.first_visible());
        for s in form::rail_sections(&self.form, &self.states, &buttons) {
            let section = &self.form.sections[s];
            let changes = section.props.iter().filter(|&&i| self.states[i].was.is_some()).count();
            let problems =
                section.props.iter().filter(|&&i| self.states[i].problem.is_some() && !self.states[i].hidden).count();
            let this = cx.entity();
            let mut row = ListRow::new(("section", s), section.name.clone())
                .compact()
                .selected(current == Some(s))
                .on_click(move |_, cx| this.update(cx, |e, cx| e.go_to_section(s, cx)));
            row = row.dimmed(!shown.contains(&s));
            if changes > 0 {
                row = row.trailing(Dot::new(
                    ("changed", s),
                    Intent::Caution,
                    format!("{changes} {}", if changes == 1 { "change" } else { "changes" }),
                ));
            }
            if problems > 0 {
                row = row.trailing(Dot::new(
                    ("problems", s),
                    Intent::Danger,
                    format!("{problems} {}", if problems == 1 { "problem" } else { "problems" }),
                ));
            }
            rail = rail.child(row);
        }
        rail
    }

    fn go_to_section(&mut self, s: usize, cx: &mut Context<Self>) {
        // Picking a folded section is asking to see it.
        if self.folded.remove(&s) {
            self.resplice();
        }
        if let Some(line) = self.lines.iter().position(|l| *l == Line::Section(s)) {
            self.list.scroll_to_top_of(line);
        }
        cx.notify();
    }

    /// Line `i` of the form.
    pub(super) fn line_element(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.lines.get(i).cloned() {
            Some(Line::Section(s)) => self.section_heading(s, cx),
            Some(Line::Subgroup(title)) => hstack()
                .pad_x(Space::S4)
                .pad_y(Space::S1)
                .child(text(Text::Caption, title).fg(Fg::Muted))
                .into_any_element(),
            Some(Line::Prop(p)) => self.prop_row(p, window, cx),
            Some(Line::Vector(parts)) => self.vector_row(&parts, window, cx),
            Some(Line::Matrix(s)) => self.matrix(s, window, cx),
            Some(Line::Buttons(g)) => self.buttons_row(g, window, cx),
            Some(Line::Off(k)) => self.off_line(k, cx),
            Some(Line::Notice(s, k)) => {
                let notice = self.ext_decor.notices.get(&s).and_then(|n| n.get(k)).cloned().unwrap_or_default();
                hstack()
                    .pad_x(Space::S4)
                    .pad_y(Space::S1)
                    .child(text(Text::Body, notice).fg(Fg::Muted))
                    .into_any_element()
            }
            None => hstack().into_any_element(),
        }
    }

    /// An extension's off line: what the manifest says, with Turn on beside it (AP-EXT-08).
    fn off_line(&self, k: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(off) = self.ext_decor.off.get(k) else { return hstack().into_any_element() };
        let this = cx.entity();
        hstack()
            .pad_x(Space::S3)
            .pad_y(Space::S2)
            .gap(Space::S3)
            .align(Align::Center)
            .child(text(Text::Body, off.text.clone()).fg(Fg::Muted))
            .child(
                Button::new(("turn-on", k), "Turn on")
                    .size(ControlSize::Compact)
                    .on_click(move |_, window, cx| this.update(cx, |e, cx| e.turn_on(k, window, cx))),
            )
            .into_any_element()
    }

    fn section_heading(&self, s: usize, cx: &mut Context<Self>) -> AnyElement {
        let section = &self.form.sections[s];
        let toggle = form::matrix_toggle(section.grid.is_some(), self.view, &self.query, self.as_list.contains(&s)).map(
            |label| {
                let this = cx.entity();
                Button::new(("matrix-toggle", s), label)
                    .kind(ButtonKind::Ghost)
                    .size(ControlSize::Compact)
                    .tooltip(form::MATRIX_TOGGLE_TIP)
                    .on_click(
                    move |_, _, cx| {
                        this.update(cx, |e, cx| {
                            if !e.as_list.remove(&s) {
                                e.as_list.insert(s);
                            }
                            e.resplice();
                            cx.notify();
                        })
                    },
                )
            },
        );
        // An extension's section says whose it is; one that folds while empty says how much it holds and opens from its
        // heading.
        let tip = section.extension.as_deref().and_then(|id| self.extension_tip_of(id, cx));
        let tag = section.extension.clone().map(|id| {
            let tag = text(Text::Mono, id).fg(Fg::Subtle);
            match &tip {
                Some(tip) => tag.tooltip(tip.clone()),
                None => tag,
            }
        });
        // The first section of an extension with an export, while it is on, offers the export (AP-EXT-16).
        let export = section.extension.as_deref().and_then(|id| {
            let first = self.form.sections.iter().position(|s| s.extension.as_deref() == Some(id)) == Some(s);
            let (_, command) = self.ext_decor.exports.iter().find(|(x, _)| x == id).filter(|_| first)?;
            let asset = self.header.name.to_string();
            let manifest = &self.ext_schemas.iter().find(|x| x.id() == id)?.manifest;
            let tip = ap_ext::export::export_tip(manifest.export.as_ref()?, &asset);
            let (this, id) = (cx.entity(), id.to_owned());
            Some(
                Button::new(("export", s), command.clone())
                    .kind(ButtonKind::Ghost)
                    .size(ControlSize::Compact)
                    .tooltip(tip)
                    .on_click(move |_, _, cx| this.update(cx, |e, cx| e.copy_export(&id, cx))),
            )
        });
        let title: AnyElement = if section.collapsible {
            let folded = self.folded.contains(&s);
            let own_of = |i: usize| self.own[i].clone();
            let held = form::set_text(form::set_count(&self.form, &self.states, &own_of, s));
            let this = cx.entity();
            hstack()
                .gap(Space::S2)
                .align(Align::Center)
                .child(
                    Button::new(("fold", s), section.name.clone())
                        .icon(if folded { Icon::ChevronRight } else { Icon::ChevronDown })
                        .kind(ButtonKind::Ghost)
                        .size(ControlSize::Compact)
                        .tooltip(if folded { "Open this section" } else { "Fold this section" })
                        .on_click(move |_, _, cx| this.update(cx, |e, cx| e.toggle_section(s, cx))),
                )
                .child(text(Text::Caption, held).fg(Fg::Subtle))
                .into_any_element()
        } else {
            let name = text(Text::BodyStrong, section.name.clone());
            match &tip {
                Some(tip) => name.tooltip(tip.clone()).into_any_element(),
                None => name.into_any_element(),
            }
        };
        hstack()
            .pad_x(Space::S3)
            .pad_y(Space::S2)
            .gap(Space::S2)
            .align(Align::Center)
            .child(title)
            .children(tag)
            .child(spacer())
            .children(export)
            .children(toggle)
            .into_any_element()
    }

    pub(super) fn label_column(&mut self, window: &Window) -> LabelColumn {
        if let Some(c) = self.label_column {
            return c;
        }
        // The rows the deffile shows and its button groups' titles; a record table has a column of its own.
        let rows = self
            .form
            .props
            .iter()
            .zip(&self.states)
            .filter(|(p, s)| !s.hidden && !p.ext.is_some_and(|x| x.list))
            .map(|(p, _)| p.def.label.as_str());
        let titles = self.groups.iter().map(|g| g.group.title.as_str());
        let column = LabelColumn::measure(rows.chain(titles), window);
        self.label_column = Some(column);
        column
    }

    /// One property's row: its editor, marks and actions.
    pub(super) fn prop_row(&mut self, p: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.prop_row_as(p, false, window, cx)
    }

    /// The row for property `p`; `bare` leaves the label out, for an editor a caption already names (AP-MTX-05).
    pub(super) fn prop_row_as(&mut self, p: usize, bare: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // ── Extensions: a record table draws its own row (records.rs) ──
        if let Some(table) = self.records_row(p, window, cx) {
            return table;
        }
        if let Some(parts) = self.parts_row(p, window, cx) {
            return parts;
        }
        self.ensure_widget(p, window, cx);
        let column = self.label_column(window);
        let def = &self.form.props[p].def;
        let st = &self.states[p];
        let this = cx.entity();
        let mut row = PropertyRow::new(("prop", p), def.label.clone(), column)
            .tip(def.key.clone(), def.description.clone(), def.default.clone())
            .tip_note(form::extension_note(def).unwrap_or_default())
            .problem(st.problem.clone())
            .inherited(st.inherited() && !st.own)
            .selected(self.selected == Some(p))
            .on_select(move |_, cx| this.update(cx, |e, cx| e.select(p, cx)));
        if bare {
            row = row.bare();
        }
        if self.stock.is_some() {
            row = row.read_only(self.disabled_text());
        } else if st.disabled {
            let hint = cx.entity();
            row = row
                .disabled(self.disabled_reason(p))
                .on_hint(move |window, cx| hint.update(cx, |e, cx| e.find_enabler(p, window, cx)));
        }
        // The value column is 360 px; compound rows 640 (AP-PROP-02).
        if matches!(self.widgets.get(&p), Some(Widget::Lines(_, shape)) if wide_for_lines(*shape)) {
            row = row.wide();
        }
        if let Some(was) = &st.was {
            let this = cx.entity();
            row =
                row.changed(was.clone()).on_undo(move |window, cx| this.update(cx, |e, cx| e.undo_row(p, window, cx)));
        } else if st.overrides() {
            let this = cx.entity();
            row = row
                .parent_value(st.parent.clone().unwrap_or_default())
                .on_use_parent(move |window, cx| this.update(cx, |e, cx| e.use_parent(p, window, cx)));
        }
        let on = st.value == "1";
        let disabled = st.disabled;
        match self.widgets.get(&p) {
            Some(Widget::Number(f)) => row.editor(f),
            Some(Widget::Choice(f, _)) => row.editor(f),
            Some(Widget::Ref(f)) => row.editor(f),
            Some(Widget::Color(f)) => row.editor(f),
            Some(Widget::Lines(f, _)) => row.editor(f).no_strike().tall(),
            Some(Widget::Text(input)) => row.editor_element(TextField::new(input).mono().locked(self.stock.is_some()).accessible_name(def.label.clone())),
            Some(Widget::File(f)) => row.editor(f).no_strike(),
            Some(Widget::Suggest(f)) => row.editor(f),
            Some(Widget::Slots(f)) => row.editor(f).no_strike().tall().wide(),
            Some(Widget::Toggle(_)) | None => {
                let this = cx.entity();
                let mut toggle = Checkbox::new(("toggle", p), toggle_label(&st.value), on).mono().accessible_name(def.label.clone());
                if let Some(Widget::Toggle(handle)) = self.widgets.get(&p) {
                    toggle = toggle.focus_handle(handle.clone());
                }
                if disabled {
                    toggle = toggle.disabled(self.disabled_reason(p));
                } else {
                    toggle = toggle.on_toggle(move |checked, window, cx| {
                        this.update(cx, |e, cx| {
                            e.write(p, Some(toggle_stored(checked).to_owned()), false, window, cx)
                        });
                    });
                }
                row.editor_element(toggle).no_strike()
            }
        }
        .into_any_element()
    }

    /// A deffile button group (AP-EDT-14): its title in the label column and its buttons in the value column.
    pub(super) fn buttons_row(&mut self, g: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let column = self.label_column(window);
        let Some(row) = self.groups.get(g) else { return hstack().into_any_element() };
        let group = &row.group;
        let mut buttons = hstack().gap(Space::S2).align(Align::Center);
        for (k, b) in group.buttons.iter().enumerate() {
            let this = cx.entity();
            let mut button = Button::new(("deffile-button", g * 64 + k), b.label.clone())
                .size(ControlSize::Compact)
                .on_click(move |_, window, cx| this.update(cx, |e, cx| e.run_button(g, k, window, cx)));
            if !group.enabled {
                button = button.disabled("The deffile disables this for the asset's current values.");
            } else if let Some(tip) = &group.tool_tip {
                button = button.tooltip(tip.clone());
            }
            buttons = buttons.child(button);
        }
        PropertyRow::new(("buttons", g), group.title.clone(), column).editor_element(buttons).into_any_element()
    }

    /// A vector's components on one row (AP-PROP-73): a box per component, labelled X/Y/Z/W or the deffile's names.
    fn vector_row(&mut self, parts: &[usize], window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        for &p in parts {
            self.ensure_widget(p, window, cx);
        }
        let column = self.label_column(window);
        let Some(&first) = parts.first() else { return hstack().into_any_element() };
        let def = &self.form.props[first].def;
        let title = def.vector_title.clone().unwrap_or_else(|| def.label.clone());
        let mut boxes = hstack().gap(Space::S2).align(Align::Center);
        let mut problems = Vec::new();
        let mut was = Vec::new();
        for &p in parts {
            let d = &self.form.props[p].def;
            let st = &self.states[p];
            let part = d.vector_part.clone().unwrap_or_else(|| d.label.clone());
            if let Some(problem) = &st.problem {
                problems.push(format!("{part}: {problem}"));
            }
            if let Some(w) = &st.was {
                was.push(format!("{part} {w}"));
            }
            if let Some(Widget::Number(f)) = self.widgets.get(&p) {
                boxes = boxes.child(text(Text::Caption, part).fg(Fg::Subtle)).child(f.clone());
            }
        }
        let keys: Vec<&str> = parts.iter().map(|&p| self.form.props[p].def.key.as_str()).collect();
        let this = cx.entity();
        let mut row = PropertyRow::new(("vector", first), title, column)
            .tip(
                keys.join(", "),
                def.description.clone(),
                form::vector_default(parts.iter().map(|&p| &self.form.props[p].def)),
            )
            .problem((!problems.is_empty()).then(|| problems.join("\n")))
            .inherited(parts.iter().all(|&p| self.states[p].inherited() && !self.states[p].own))
            .selected(self.selected.is_some_and(|s| parts.contains(&s)))
            .on_select(move |_, cx| this.update(cx, |e, cx| e.select(first, cx)))
            .wide()
            .editor_element(boxes);
        if !was.is_empty() {
            let (this, parts) = (cx.entity(), parts.to_vec());
            row = row.changed(was.join(" · ")).on_undo(move |window, cx| {
                this.update(cx, |e, cx| {
                    for &p in &parts {
                        if e.states[p].was.is_some() {
                            e.undo_row(p, window, cx);
                        }
                    }
                })
            });
        } else if parts.iter().any(|&p| self.states[p].overrides()) {
            let (this, parts) = (cx.entity(), parts.to_vec());
            row = row.on_use_parent(move |window, cx| {
                this.update(cx, |e, cx| {
                    for &p in &parts {
                        if e.states[p].overrides() {
                            e.use_parent(p, window, cx);
                        }
                    }
                })
            });
        }
        row.into_any_element()
    }

    /// A section's keys as a grid (AP-MTX-05..13), with the selected square's property under it.
    fn matrix(&mut self, s: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(grid) = self.form.sections[s].grid.clone() else { return hstack().into_any_element() };
        let props: Vec<Option<usize>> = (0..grid.rows.len())
            .flat_map(|r| (0..grid.columns.len()).map(move |c| (r, c)))
            .map(|(r, c)| grid.key(r, c).and_then(|k| self.form.find(k)))
            .collect();
        let cell = |p: Option<usize>| -> MatrixCell {
            let Some(p) = p else {
                return MatrixCell {
                    tip: "No such property".into(),
                    state: MatrixCellState::None,
                    ..Default::default()
                };
            };
            let st = &self.states[p];
            let def = &self.form.props[p].def;
            if st.hidden {
                return MatrixCell {
                    tip: "Hidden for this asset".into(),
                    state: MatrixCellState::None,
                    ..Default::default()
                };
            }
            let shown = square_text(def, &st.value);
            let state = square_state(st);
            MatrixCell { text: shown.into(), tip: format!("{}\n{}", def.key, st.value).into(), state }
        };
        let cells: Vec<MatrixCell> = props.iter().map(|p| cell(*p)).collect();
        let columns = grid.columns.len();
        let at = *self.matrix_at.entry(s).or_insert_with(|| initial_square(&cells, columns));
        let selected = props.get(at.0 * columns + at.1).copied().flatten();
        let this = cx.entity();
        // Delete clears a value only when the square has one (AP-MTX-10).
        let clear_target = selected.filter(|&p| clearable(&self.states[p]));
        let matrix = KeyMatrix::new(
            ("matrix", s),
            self.form.sections[s].name.clone(),
            grid.rows.iter().map(|r| SharedString::from(r.clone())).collect(),
            grid.columns.iter().map(|c| SharedString::from(c.clone())).collect(),
            cells,
        )
        .selected(Some(at))
        .on_select({
            let this = this.clone();
            move |r, c, _, cx| {
                this.update(cx, |e, cx| {
                    e.matrix_at.insert(s, (r, c));
                    cx.notify();
                })
            }
        })
        .on_clear({
            let this = this.clone();
            move |window, cx| {
                if let Some(p) = clear_target {
                    this.update(cx, |e, cx| e.write(p, Some(String::new()), false, window, cx));
                }
            }
        })
        .on_edit(move |window, cx| {
            if let Some(p) = selected {
                this.update(cx, |e, cx| e.focus_widget(p, window, cx));
            }
        });
        let (label, editor) = match selected {
            Some(p) if !self.states[p].hidden => {
                (format!("{} · {}", grid.rows[at.0], grid.columns[at.1]), self.prop_row_as(p, true, window, cx))
            }
            _ => (String::new(), text(Text::Body, "The deffile has no property for this square").fg(Fg::Subtle).into_any_element()),
        };
        let matrix = matrix.editor(label, editor);
        vstack().pad_x(Space::S3).pad_y(Space::S2_5).child(matrix).into_any_element()
    }

    fn form_element(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.reserve_heights();
        let this = cx.entity();
        let hidden_matches = if self.query.is_empty() {
            0
        } else {
            self.form
                .props
                .iter()
                .zip(&self.states)
                .enumerate()
                .filter(|(i, (p, s))| {
                    s.hidden && p.def.extension.is_empty() && form::matches_row(&self.form, *i, s, form::query_for(&self.form, *i, &self.query))
                })
                .count()
        };
        FlowList::new("form", "Properties", &self.list, move |i, window, cx| {
            this.update(cx, |e, cx| e.line_element(i, window, cx))
        })
        .empty(match &self.stock {
            Some(panel) => panel.empty_text.clone(),
            None => form::empty_text(self.view, &self.query, hidden_matches),
        })
        .into_any_element()
    }
}

/// The 8 px hairline between the editor and the right column: draggable in the Edit layout (saved by this splitter
/// alone), a plain line in the Preview layout where the editor is capped (AP-SHELL-27).
pub(crate) fn right_splitter(fit: layout::Fit, preview_layout: bool, cx: &App) -> AnyElement {
    if preview_layout {
        return titanium::workspace::static_handle(cx).into_any_element();
    }
    let body = fit.editor + layout::HANDLE + fit.right;
    let (min, max) = layout::right_limits(body);
    Splitter::new("right-split", Edge::Trailing, fit.right, min, max)
        .hairline()
        .label("Resize the right column")
        .on_resize(|w, _, cx| crate::preview::drag_right(w, cx))
        .into_any_element()
}

impl Render for AssetEditor {
    #[allow(clippy::too_many_lines, reason = "the editor's frame: layout, the key scope and the panes in one place")]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // ── Layout (chrome/layout.rs): what the right column holds, how wide everything is, and the splitters ──
        let contents = self.right_contents(cx);
        let maximized = crate::preview::maximized(cx);
        let preview_layout = maximized && !self.is_anim_tab();
        let size = window.bounds().size;
        let fit = crate::chrome::fit_now(f32::from(size.width), contents != Right::Hidden, self.is_anim_tab(), cx);
        crate::preview::note_layout(contents, fit.right, (f32::from(size.width), f32::from(size.height)), cx);
        let measure = crate::preview::measure_cells(cx);
        let mut split = (contents != Right::Hidden).then(|| right_splitter(fit, preview_layout, cx));
        // ── end Layout ──
        // ── The xanim editor (anim_panel/): the preview over the notetracks dock, the panel on the right ──
        let anim = if self.is_anim_tab() {
            let anim_header = self.header_element(window, cx);
            let panel_at = (contents == Right::Properties).then(|| (fit.right, split.take()));
            self.anim_layout(anim_header, panel_at, window, cx)
        } else {
            None
        };
        // The keyboard moved into another row (Tab, a click in its editor): that row is the selected one, and the
        // Inspector follows (AP-EDT-24).
        let focused = self.focused_prop(window, cx);
        if focused != self.last_focus {
            self.last_focus = focused;
            if focused.is_some() {
                self.selected = focused;
            }
        }
        // The Inspector redraws only when what it shows moved (the store, the selection, the view): inspector.rs.
        // ── Preview (preview/): docked above the Inspector, or compact beside an xanim's form; the Preview layout
        // tucks the Inspector away and gives the preview the room. ──
        let docked = crate::preview::docked(self.id, cx);
        let compact = crate::preview::compact(self.id, cx);
        // An xanim's editor holds its preview; its form takes the right column instead of the Inspector (AP-PREV-58).
        // A docked recoil preview takes the column; the Inspector gives way (AP-PREV-03). The column's width is the
        // preview's corner grip's and the splitter's (AP-PREV-57, AP-SHELL-27).
        let inspector = matches!(contents, Right::Both { .. } | Right::InspectorOnly)
            .then(|| titanium::preview_parts::cached_view_px(&self.inspector_view, fit.right));
        let column = match contents {
            Right::Hidden | Right::Properties => None,
            Right::PreviewOnly => docked,
            Right::InspectorOnly => inspector.map(|i| hstack().grow().child(i).into_any_element()),
            Right::Both { .. } => {
                let height = crate::preview::preview_height(cx);
                let divider = RowSplitter::new("preview-split", height)
                    .sizes_above()
                    .hairline()
                    .label("Resize the preview and the Inspector")
                    .on_resize(|h, _, cx| crate::preview::drag_height(h, cx));
                Some(
                    vstack()
                        .fill()
                        .children(docked)
                        .child(divider)
                        .children(inspector.map(|i| hstack().grow().child(i)))
                        .into_any_element(),
                )
            }
        };
        let right = column.map(|column| {
            // The Preview layout gives the column what the capped editor leaves; otherwise it is the width fitted.
            let mut pane = titanium::workspace::Column::new((!preview_layout).then_some(fit.right), column);
            if let Some((_, cell)) = &measure {
                pane = pane.measure(cell);
            }
            pane
        });
        let form_card = match compact {
            Some(_) if !maximized => Card::new().flat().width(Width::Dialog560),
            _ if preview_layout => Card::new().flat().width_px(fit.editor),
            _ => Card::new().flat().grow(),
        };
        let compact = compact.map(|c| Card::new().flat().holed().grow().child(c));
        // ── end Preview ──
        let filter = self.filter.clone();
        let (escape_this, down_this, up_this, keys_this, undo_this, redo_this) =
            (cx.entity(), cx.entity(), cx.entity(), cx.entity(), cx.entity(), cx.entity());
        let (undo_filter, redo_filter) = (self.filter.clone(), self.filter.clone());
        let scope = key_scope("AssetEditor", &self.focus)
            // Ctrl+Z / Ctrl+Y in a field act on the asset, after throwing away what was typed (AP-UNDO-14); the
            // filter keeps its own text undo.
            .capture_action(move |_: &InputUndo, window, cx| {
                if !undo_filter.read(cx).focus_handle(cx).is_focused(window) {
                    cx.stop_propagation();
                    undo_this.update(cx, |e, cx| e.history(true, window, cx));
                }
            })
            .capture_action(move |_: &InputRedo, window, cx| {
                if !redo_filter.read(cx).focus_handle(cx).is_focused(window) {
                    cx.stop_propagation();
                    redo_this.update(cx, |e, cx| e.history(false, window, cx));
                }
            })
            .on_action(move |_: &InputEscape, window, cx| {
                if filter.read(cx).focus_handle(cx).is_focused(window) {
                    escape_this.update(cx, |e, cx| e.filter_escape(window, cx));
                } else if !escape_this.update(cx, |e, cx| e.revert_typing(window, cx)) {
                    cx.propagate();
                }
            })
            .on_action(move |_: &InputMoveDown, window, cx| {
                down_this.update(cx, |e, cx| {
                    if e.filter.read(cx).focus_handle(cx).is_focused(window) {
                        e.focus_first_row(window, cx);
                    } else if !e.walk_rows(true, window, cx) {
                        cx.propagate();
                    }
                })
            })
            .on_action(move |_: &InputMoveUp, window, cx| {
                if !up_this.update(cx, |e, cx| e.walk_rows(false, window, cx)) {
                    cx.propagate();
                }
            })
            // Over a control that doesn't use the arrows (an idle number, a swatch), they walk the rows too.
            .on_key_down(move |event, window, cx| {
                let k = &event.keystroke;
                if (k.key == "up" || k.key == "down")
                    && !k.modifiers.modified()
                    && keys_this.update(cx, |e, cx| e.walk_rows(k.key == "down", window, cx))
                {
                    cx.stop_propagation();
                }
            });
        if let Some(anim) = anim {
            return scope.child(anim);
        }
        let body = measure.as_ref().map(|(body, _)| titanium::workspace::measure(body));
        scope.child(
            hstack()
                .fill()
                .children(compact)
                .child(form_card.child(self.header_view.clone()).child(cached_grow(&self.form_view)))
                .children(split.filter(|_| right.is_some()))
                .children(right)
                .children(body),
        )
    }
}

#[cfg(test)]
mod header_tests {
    use super::*;

    #[test]
    fn ap_edt_08_header_words() {
        assert_eq!(crumb_text("zm_castle", "weapon"), "zm_castle  /  weapon");
        assert_eq!(overrides_text(1), "1 override");
        assert_eq!(overrides_text(0), "0 overrides");
        assert_eq!(overrides_text(12), "12 overrides");
        assert_eq!(MISSING_PARENT, ", which isn't in any loaded GDT");
    }

    #[test]
    fn ap_edt_09_opened_from_words() {
        assert_eq!(opened_from_text("ar_standard"), "· opened from ar_standard");
    }

    #[test]
    fn ap_edt_41_menu_greys_out_what_cannot_run() {
        let none = MenuFacts::default();
        assert_eq!(header_reason(Command::GoToParent, &none), Some("No parent to open"));
        assert!(header_reason(Command::Underive, &none).is_some());
        assert!(header_reason(Command::ChangeWeaponClass, &none).is_some());
        assert_eq!(header_reason(Command::UndoAllChanges, &none), Some("Nothing changed on this asset"));
        assert!(header_reason(Command::RestorePrevious, &none).is_some());
        assert_eq!(header_reason(Command::Rename, &none), None);
        assert_eq!(header_reason(Command::Pin, &none), None);
        let all = MenuFacts { changes: 2, parent_loaded: true, weapon: true, gdt_read: true, pinned: true };
        for c in [
            Command::GoToParent,
            Command::Underive,
            Command::ChangeWeaponClass,
            Command::UndoAllChanges,
            Command::RestorePrevious,
        ] {
            assert_eq!(header_reason(c, &all), None, "{c:?}");
        }
    }
}

/// What a matrix square shows (AP-MTX-06): a toggle On/Off, a choice its label, anything else the part after the last
/// `\` or `/` (the folder repeats down a column). The square clips it from the front when it is too long.
pub(super) fn square_text(def: &PropertyDef, value: &str) -> String {
    match def.kind {
        PropertyKind::Toggle => toggle_label(value).to_owned(),
        PropertyKind::Choice => def.choice_label(value),
        _ => value.rsplit(['\\', '/']).next().unwrap_or_default().to_owned(),
    }
}

/// A toggle's label (AP-PROP-11): "1" reads On, anything else Off, so "" and "true" read Off.
pub(super) fn toggle_label(value: &str) -> &'static str {
    if value == "1" { "On" } else { "Off" }
}

/// What a toggle stores (AP-PROP-11): 1 for On, 0 for Off.
pub(super) fn toggle_stored(checked: bool) -> &'static str {
    if checked { "1" } else { "0" }
}

/// Whether a line list's row takes the wide 640 px value column (AP-PROP-02): every shape but the plain list.
pub(super) fn wide_for_lines(shape: ap_model::lines::LineShape) -> bool {
    shape != ap_model::lines::LineShape::Plain
}

/// A square's state (AP-MTX-07): a problem wins over a change.
fn square_state(st: &form::PropState) -> MatrixCellState {
    if st.problem.is_some() {
        MatrixCellState::Problem
    } else if st.was.is_some() {
        MatrixCellState::Changed
    } else {
        MatrixCellState::Value
    }
}

/// The square selected first (AP-MTX-08): the first holding a value that no rule hides, else the first that is not
/// none.
fn initial_square(cells: &[MatrixCell], columns: usize) -> (usize, usize) {
    let first_valued = cells.iter().position(|c| c.state != MatrixCellState::None && !c.text.is_empty());
    let first = first_valued.or_else(|| cells.iter().position(|c| c.state != MatrixCellState::None)).unwrap_or(0);
    (first / columns.max(1), first % columns.max(1))
}

/// Delete and Backspace clear a square only when it has a value (AP-MTX-10).
fn clearable(st: &form::PropState) -> bool {
    !st.hidden && !st.value.is_empty()
}

#[cfg(test)]
mod matrix_tests {
    use super::*;

    #[test]
    fn ap_prop_11_a_toggle_reads_1_as_on_and_stores_1_or_0() {
        for (value, label) in [("1", "On"), ("0", "Off"), ("", "Off"), ("true", "Off"), ("x", "Off")] {
            assert_eq!(toggle_label(value), label, "{value:?}");
        }
        assert_eq!(toggle_stored(true), "1");
        assert_eq!(toggle_stored(false), "0");
        assert_eq!(square_text(&def(PropertyKind::Toggle), "true"), "Off");
    }

    #[test]
    fn ap_prop_02_only_a_compound_line_list_takes_the_wide_value_column() {
        use ap_model::lines::LineShape;
        assert!(!wide_for_lines(LineShape::Plain));
        for shape in [LineShape::Bone, LineShape::Material, LineShape::SkinOverride] {
            assert!(wide_for_lines(shape), "{shape:?}");
        }
    }

    fn def(kind: PropertyKind) -> PropertyDef {
        PropertyDef::new("k", "K", "S", kind, "")
    }

    #[test]
    fn ap_mtx_06_a_square_shows_on_off_a_choice_label_or_the_file_part_of_a_path() {
        assert_eq!(square_text(&def(PropertyKind::Toggle), "1"), "On");
        assert_eq!(square_text(&def(PropertyKind::Toggle), "0"), "Off");
        let mut choice = def(PropertyKind::Choice);
        choice.choices = vec!["a".into(), "b".into()];
        choice.choice_labels = Some(vec!["Alpha".into(), "Beta".into()]);
        assert_eq!(square_text(&choice, "b"), "Beta");
        assert_eq!(square_text(&def(PropertyKind::Text), r"sound\zm\aliases\kick"), "kick");
        assert_eq!(square_text(&def(PropertyKind::AssetRef), "fx/muzzle/flash"), "flash");
        assert_eq!(square_text(&def(PropertyKind::Text), ""), "");
    }

    fn cell(state: MatrixCellState, text: &str) -> MatrixCell {
        MatrixCell { text: text.into(), tip: "".into(), state }
    }

    #[test]
    fn ap_mtx_07_a_problem_square_overrides_a_changed_one() {
        let mut st = form::PropState { was: Some("1".into()), ..Default::default() };
        assert_eq!(square_state(&st), MatrixCellState::Changed);
        st.problem = Some("bad".into());
        assert_eq!(square_state(&st), MatrixCellState::Problem);
        assert_eq!(square_state(&form::PropState::default()), MatrixCellState::Value);
    }

    #[test]
    fn ap_mtx_08_the_first_valued_square_is_selected_else_the_first_that_exists() {
        use MatrixCellState::{None as Nothing, Value};
        let cells = [cell(Nothing, ""), cell(Value, ""), cell(Value, "x"), cell(Value, "y")];
        assert_eq!(initial_square(&cells, 2), (1, 0));
        let empty = [cell(Nothing, ""), cell(Value, ""), cell(Value, "")];
        assert_eq!(initial_square(&empty, 3), (0, 1));
        assert_eq!(initial_square(&[], 3), (0, 0));
    }

    #[test]
    fn ap_mtx_10_delete_clears_only_a_square_that_has_a_value() {
        let valued = form::PropState { value: "3".into(), ..Default::default() };
        assert!(clearable(&valued));
        assert!(!clearable(&form::PropState::default()));
        assert!(!clearable(&form::PropState { value: "3".into(), hidden: true, ..Default::default() }));
    }
}
