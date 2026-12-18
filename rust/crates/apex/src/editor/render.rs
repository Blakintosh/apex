//! Drawing the editor: the header (AP-EDT-08, -41), the view tabs and filter (AP-EDT-18, -20), the section rail
//! (AP-EDT-23), the form's lines (AP-EDT-15..17, AP-PROP-29, -40..42) as the control deck lays them out (deck.rs:
//! flags, LOD cards, the falloff curve) and the key matrix (AP-MTX).

use ap_gdf::{PropertyDef, PropertyKind};
use titanium::actions::{Focusable as _, InputEscape, InputMoveDown, InputMoveUp, InputRedo, InputUndo};
use titanium::prelude::*;

use super::deck::{self, DeckLine, LodCard};
use super::form::{self, Counts, View};
use super::widgets::Widget;
use super::{AssetEditor, EditorEvent};
use crate::chrome::layout::{self, Right};
use crate::commands::{self, Command};

/// The falloff plot's height, and its dots' radius.
const LOD_PLOT_HEIGHT: f32 = 68.;
const LOD_DOT_RADIUS: f32 = 3.;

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

/// The header's mark of a tab opened by following a reference (AP-EDT-09): these words, then the asset's name in the
/// identifiers' face.
pub(super) const OPENED_FROM: &str = "· opened from";

/// The mark a view tab carries beside its count (AP-EDT-18): amber on Changed and rose on Problems while they hold
/// something; an empty view, and All, Set and Overrides, none.
pub(super) fn view_intent(view: View, count: usize) -> Option<Intent> {
    match view {
        _ if count == 0 => None,
        View::Changed => Some(Intent::Caution),
        View::Problems => Some(Intent::Danger),
        View::All | View::Set | View::Overrides => None,
    }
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

    /// The asset's name in the Title style and the breadcrumb in small mono (the GDT and type are identifiers, as the
    /// parent's name under it is), both selectable text: a drag or double click selects, Ctrl+C copies. No tooltip:
    /// the name says it.
    fn header_texts(&self, _: &App) -> (AnyElement, AnyElement) {
        let selectable = |state: &Entity<TextInput>, style: Text, fg: Fg, name: &'static str| {
            TextField::new(state).selectable().style(style).fg(fg).accessible_name(name).into_any_element()
        };
        let name = selectable(&self.name_input, Text::Title, Fg::Default, "Asset name");
        let crumb = selectable(&self.crumb_input, Text::MonoSmall, Fg::Muted, "Where this asset is");
        (crumb, name)
    }

    /// The asset's type as its family-tinted icon (or 2-character micro-code tile) beside its name, matching the
    /// Explorer tree and tabs without repeating the type's word from the breadcrumb.
    fn kind_mark(&self) -> Option<Glyph> {
        let kind = self.header.kind.trim();
        if kind.is_empty() {
            return None;
        }
        let family = crate::explorer::kind_of(kind);
        if let Some(code) = crate::explorer::code_of(kind) {
            Some(Glyph::code(code, family, kind.to_owned()))
        } else {
            crate::explorer::icon_of(kind).map(|icon| Glyph::new(icon, None, kind.to_owned()).kind(family))
        }
    }

    /// The header's two lines in one rhythm, the same for every normal asset: the crumb, then the name row (the
    /// type's icon, the name, optional inline parent/source meta, and `actions`). Because parent info sits inline on
    /// the name row and hides when there is none, every normal asset keeps the exact same height and switching tabs
    /// moves nothing (AP-EDT-08). Shipped stock assets may pass a third `extra_meta` line for zone info.
    fn header_lines(
        crumb: AnyElement,
        mark: Option<Glyph>,
        name: AnyElement,
        inline_meta: Option<AnyElement>,
        actions: impl IntoElement,
        extra_meta: Option<AnyElement>,
    ) -> Stack {
        vstack()
            .pad_x(Space::S5)
            .pad_y(Space::S1)
            .child(crumb)
            .child(
                hstack()
                    .gap(Space::S2)
                    .min_height(ControlSize::Compact)
                    .align(Align::Center)
                    .children(mark)
                    .child(vstack().grow().child(name))
                    .children(inline_meta)
                    .child(actions),
            )
            .children(extra_meta.map(|m| hstack().min_height(ControlSize::Compact).align(Align::Center).child(m)))
    }

    /// "Copied" with a check, in the name row's growing room just before its buttons, while a copy is fresh
    /// (transient.rs): it takes no room the buttons or the name use, so nothing moves when it comes or goes.
    fn confirmation_mark(&self) -> Option<Stack> {
        self.confirmation_now().map(|word| {
            hstack()
                .gap(Space::S1)
                .align(Align::Center)
                .child(Glyph::new(Icon::Check, Some(Intent::Positive), ""))
                .child(text(Text::Caption, word).fg(Fg::Muted))
        })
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
        // What a shipped asset references, as the helper's walk found it: a list in a dialog (AP-EDT-27).
        let uses = cx.entity();
        actions = actions.child(
            Button::new("stock-uses", format!("Uses {}…", panel.uses.len()))
                .tooltip("The assets this one references")
                .kind(ButtonKind::Ghost)
                .size(ControlSize::Compact)
                .on_click(move |_, window, cx| uses.update(cx, |e, cx| e.show_links(super::links::Which::Uses, window, cx))),
        );
        let (crumb, name) = self.header_texts(cx);
        let banner = (!panel.banner.is_empty()).then(|| {
            hstack()
                .gap(Space::S3)
                .align(Align::Center)
                .pad(Space::S3)
                .radius(Radius::Sm)
                .border(Border::Default)
                .child(Glyph::new(Icon::Info, None, ""))
                .child(vstack().grow().child(text(Text::Body, panel.banner.clone()).fg(Fg::Muted)))
        });
        let use_note = (!panel.use_note.is_empty()).then(|| {
            text(Text::Caption, panel.use_note.clone()).fg(Fg::Subtle).truncate().tooltip(panel.use_note.clone())
        });
        // The normal header's three lines, then the banner and the note under them with their own air.
        let actions = hstack().gap(Space::S2).align(Align::Center).child(Badge::new("Read-only")).child(actions);
        let info = (!panel.info.is_empty())
            .then(|| text(Text::Caption, panel.info.clone()).fg(Fg::Muted).truncate().tooltip(panel.info.clone()).into_any_element());
        let extra = (banner.is_some() || use_note.is_some())
            .then(|| vstack().gap(Space::S1).pad_x(Space::S5).pad_y(Space::S1).children(banner).children(use_note));
        vstack().child(Self::header_lines(crumb, self.kind_mark(), name, None, actions, info)).children(extra).into_any_element()
    }

    fn normal_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let run = move |c: Command| {
            let this = this.clone();
            commands::item(c, move |c, _, cx| this.update(cx, |_, cx| cx.emit(EditorEvent::Run(c))))
        };
        let facts = self.menu_facts(cx);
        let run = |c: Command| run(c).disabled(header_reason(c, &facts));
        // What the asset uses, what uses it, and its family: each a list in a dialog (AP-EDT-27).
        let lists = cx.entity();
        let links = move |which: super::links::Which| {
            let lists = lists.clone();
            MenuEntry::item(format!("{}…", which.title()), move |window, cx| lists.update(cx, |e, cx| e.show_links(which, window, cx)))
        };
        // The selected property's value, looked for in every asset: the menu names it.
        let find = {
            let this = cx.entity();
            let label = match self.selected_value() {
                Some((key, value)) => super::find_label(&key, &value),
                None => Command::FindByValue.info().name.to_owned(),
            };
            MenuEntry::item(label, move |_, cx| this.update(cx, |_, cx| cx.emit(EditorEvent::Run(Command::FindByValue))))
                .disabled(self.find_by_value_reason())
        };
        // Copy name copies here, so the header can say "Copied" where the user is looking.
        let copy_name = {
            let this = cx.entity();
            commands::item(Command::CopyName, move |_, _, cx| this.update(cx, |e, cx| e.copy_name(cx)))
        };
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
            copy_name,
            run(Command::Pin).checked(facts.pinned),
            run(Command::Reveal),
            MenuEntry::Separator,
            links(super::links::Which::Uses),
            links(super::links::Which::UsedBy),
            links(super::links::Which::Family),
            find,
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
        let this = cx.entity();
        let show_in_tree = IconButton::new("show-in-tree", Icon::PanelOpen, "Show in tree (Alt F1)")
            .size(ControlSize::Compact)
            .on_click(move |_, _, cx| this.update(cx, |_, cx| cx.emit(EditorEvent::Run(Command::Reveal))));
        let (crumb, name) = self.header_texts(cx);
        // One height for the three: compact, centred on the name.
        let actions = hstack()
            .gap(Space::S2)
            .align(Align::Center)
            .children(self.confirmation_mark())
            .child(show_in_tree)
            .child(compare)
            .child(MenuButton::new("more", "More actions", more).icon(Icon::More).size(ControlSize::Compact));
        Self::header_lines(crumb, self.kind_mark(), name, self.based_on(cx), actions, None)
    }

    /// "Based on {parent} · N overrides" (or the missing-parent warning) and optional "opened from {asset}", shown
    /// inline beside the asset name only when present. Assets with no parent show nothing extra.
    fn based_on(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let h = &self.header;
        let opened = self.opened_from.clone().map(|from| {
            hstack()
                .gap(Space::S1)
                .align(Align::Center)
                .child(text(Text::Caption, OPENED_FROM).fg(Fg::Subtle))
                .child(text(Text::MonoSmall, from.clone()).fg(Fg::Subtle).truncate().tooltip(format!("Opened from {from}")))
        });
        let Some(parent) = h.parent.clone() else {
            return opened.map(|o| o.into_any_element());
        };
        let mut line = hstack().gap(Space::S1).align(Align::Center).child(text(Text::Caption, "Based on").fg(Fg::Muted));
        if h.parent_missing {
            line = line
                .child(text(Text::MonoSmall, parent))
                .child(text(Text::Caption, MISSING_PARENT).intent(Intent::Danger));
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
        Some(
            line.child(text(Text::Caption, "·").fg(Fg::Subtle))
                .child(text(Text::Caption, overrides_text(n)).fg(Fg::Muted))
                .children(opened)
                .into_any_element(),
        )
    }

    /// The view tabs with their counts, the filter, and Add property in the Set view. The filter box gives way first:
    /// from 220 px down to 140, then it folds to a ⌕ button that opens it across the row (AP-EDT-20).
    fn toolbar(&self, piece: &WeakEntity<super::views::PieceView>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let views: Vec<View> =
            View::ALL.into_iter().filter(|v| *v != View::Overrides || self.header.parent.is_some()).collect();
        // The names as the options and the numbers as the kit's counts, dimmer and in mono after each name.
        let labels = views.iter().map(|v| SharedString::from(v.name())).collect();
        let counts: Vec<usize> = views.iter().map(|v| Counts::of(*v, &self.counts)).collect();
        let intents = views.iter().zip(&counts).map(|(v, n)| view_intent(*v, *n)).collect();
        let selected = views.iter().position(|v| *v == self.view).unwrap_or(0);
        let this = cx.entity();
        let tabs = Segmented::new("views", "Show", labels, selected).counts(counts).intents(intents).on_pick(move |i, _, cx| {
            if let Some(view) = views.get(i).copied() {
                this.update(cx, |e, cx| e.set_view(view, cx));
            }
        });
        // The Surface filter (surface.rs): a material's chip, off until pressed; it narrows whichever view is picked.
        let surface_rows = self.surface_count();
        let surface_chip = (surface_rows > 0).then(|| {
            let this = cx.entity();
            let on = self.narrow.surface;
            FilterChip::new("surface-filter", super::surface::chip_text(surface_rows), Intent::Accent)
                .active(on)
                .on_toggle(move |_, cx| this.update(cx, |e, cx| e.set_surface(!on, cx)))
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
            hstack().grow().child(SearchField::new(&self.filter).shortcut("Ctrl+F").width_px(row)).into_any_element()
        } else {
            let tabs = measured(
                &self.tabs_w,
                hstack().gap(Space::S2).align(Align::Center).child(tabs).children(surface_chip).children(add),
            )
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
                    .shortcut("Ctrl+F")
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

    /// The header and the toolbar, drawn by the header's view (views.rs), with a hairline under them: the rail and the
    /// deck sit framed below it.
    pub(super) fn header_piece(&self, piece: WeakEntity<super::views::PieceView>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let header = self.header_element(window, cx);
        let toolbar = self.toolbar(&piece, cx);
        vstack().child(header).child(toolbar).child(divider()).into_any_element()
    }

    /// The section rail and the form, drawn by the form's cached view (views.rs). A scroll of the form notifies that
    /// view, so the rail's current section follows it. Because each section is framed in its own box, no separate
    /// vertical hairline is needed between the rail and the boxes.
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
        let mut rail = vstack().gap(Space::S0_5).pad(Space::S2).width(Width::SectionRail).scroll("rail");
        let shown: std::collections::HashSet<usize> =
            self.deck.iter().filter_map(|l| if let DeckLine::Section(s) = l { Some(*s) } else { None }).collect();
        let buttons: Vec<usize> = self.groups.iter().map(|g| g.section).collect();
        let current = deck::current_section(&self.deck, self.list.first_visible());
        for s in form::rail_sections(&self.form, &self.states, &buttons) {
            let section = &self.form.sections[s];
            let changes = section.props.iter().filter(|&&i| self.states[i].was.is_some()).count();
            let problems =
                section.props.iter().filter(|&&i| self.states[i].problem.is_some() && !self.states[i].hidden).count();
            let this = cx.entity();
            let row = RailItem::new(("section", s), section.name.clone())
                .selected(current == Some(s))
                .dimmed(!shown.contains(&s))
                .changes((changes > 0).then(|| {
                    SharedString::from(format!("{changes} {}", if changes == 1 { "change" } else { "changes" }))
                }))
                .problems((problems > 0).then(|| {
                    SharedString::from(format!("{problems} {}", if problems == 1 { "problem" } else { "problems" }))
                }))
                .on_click(move |_, cx| this.update(cx, |e, cx| e.go_to_section(s, cx)));
            rail = rail.child(row);
        }
        rail
    }

    fn go_to_section(&mut self, s: usize, cx: &mut Context<Self>) {
        // Picking a folded section is asking to see it.
        if self.folded.remove(&s) {
            self.resplice();
        }
        if let Some(line) = self.deck.iter().position(|l| *l == DeckLine::Section(s)) {
            self.list.scroll_to_top_of(line);
        }
        // The first row under the heading says where the pick landed.
        if let Some(p) = deck::first_row_of(&self.deck, s) {
            self.mark_arrival(p, cx);
        }
        cx.notify();
    }

    /// Line `i` of the deck, in its part of its section's box: the list draws a section as one framed plate, a line
    /// at a time (`SectionSlice`), so virtualisation and the keys see the same lines as before.
    pub(super) fn line_element(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (edge, first, body_top) = deck::slice_edge(&self.deck, i);
        let line = self.line_content(i, window, cx);
        SectionSlice::new(edge, line).first(first).body_top(body_top).into_any_element()
    }

    /// What line `i` of the deck draws inside its slice.
    fn line_content(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.deck.get(i).cloned() {
            Some(DeckLine::Section(s)) => self.section_heading(s, cx),
            Some(DeckLine::Subgroup(title)) => FormSubheading::new(title).into_any_element(),
            Some(DeckLine::Prop(p)) => self.prop_row(p, window, cx),
            Some(DeckLine::Flags(props)) => self.flags_row(&props, window, cx),
            Some(DeckLine::LodCurve) => self.lod_curve_card(),
            Some(DeckLine::LodRow(cards)) => self.lod_row(&cards, window, cx),
            Some(DeckLine::Vector(parts)) => self.vector_row(&parts, window, cx),
            Some(DeckLine::Matrix(s)) => self.matrix(s, window, cx),
            Some(DeckLine::Buttons(g)) => self.buttons_row(g, window, cx),
            Some(DeckLine::Off(k)) => self.off_line(k, cx),
            Some(DeckLine::Notice(s, k)) => {
                let notice = self.ext_decor.notices.get(&s).and_then(|n| n.get(k)).cloned().unwrap_or_default();
                hstack()
                    .pad_x(Space::S3)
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
        // A box of its own: its words start on the headings' edge.
        hstack()
            .pad_x(Space::S4)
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
        let changed = section.props.iter().filter(|&&i| self.states[i].was.is_some()).count();
        // While a query stands, the heading says how many of its rows it found.
        let matches = form::match_count(&self.form, &self.states, s, &self.query);
        let actions = ||hstack().gap(Space::S2).align(Align::Center).children(tag).children(export).children(toggle);
        if section.collapsible {
            let folded = self.folded.contains(&s);
            let own_of = |i: usize| self.own[i].clone();
            let held = form::set_count(&self.form, &self.states, &own_of, s);
            let fields = section.props.iter().filter(|&&i| !self.states[i].hidden).count();
            let count = format!("{fields} {}", if fields == 1 { "field" } else { "fields" });
            let status = if matches > 0 { form::heading_detail(matches, changed) } else { form::fold_status(changed, held) };
            let this = cx.entity();
            let header = CollapsibleHeader::new(("fold", s), section.name.clone())
                .count(count)
                .status(status)
                .open(!folded)
                .on_toggle(move |_, cx| this.update(cx, |e, cx| e.toggle_section(s, cx)));
            // The head of its box: inset 4 px, as a body row is, so its title starts on the labels' edge.
            return hstack()
                .pad_x(Space::S1)
                .pad_y(Space::S0_5)
                .gap(Space::S2)
                .align(Align::Center)
                .child(vstack().grow().child(header))
                .child(actions())
                .into_any_element();
        }
        // Every section folds from its title, as in APE; the fold lasts while the tab is open. The heading is its box's
        // header bar.
        let this = cx.entity();
        let mut heading = SectionHeading::new(section.name.clone())
            .boxed()
            .detail(form::heading_detail(matches, changed))
            .actions(actions())
            .fold(("fold", s), !self.folded.contains(&s), move |_, cx| this.update(cx, |e, cx| e.toggle_section(s, cx)));
        if let Some(tip) = tip {
            heading = heading.tip(tip);
        }
        heading.into_any_element()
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
        let slots = matches!(self.widgets.get(&p), Some(Widget::Slots(_)));
        let problem = if slots { self.slots_problem(p, cx).unwrap_or_else(|| st.problem.clone()) } else { st.problem.clone() };
        let mut row = PropertyRow::new(("prop", p), def.label.clone(), column)
            .tip(def.key.clone(), def.description.clone(), def.default.clone())
            .tip_note(form::extension_note(def).unwrap_or_default())
            .problem(problem)
            .inherited(st.inherited() && !st.own);
        // The row a jump just landed on flashes once (transient.rs); the flash moves nothing.
        if let Some(pulse) = self.row_flash(p) {
            row = row.flash(pulse);
        }
        // A slot list sits alone under its section's heading, which already names it: no label, and the list takes the
        // label's room. A click doesn't select it either: its rows are what's picked, and the inspector has nothing to
        // add about the list as a whole.
        if slots {
            row = row.bare();
        } else {
            // A right-click on the row: Find assets with this value, for this row's own value (AP-BRW-25).
            let find = {
                let this = this.clone();
                let has_value = !st.value.trim().is_empty();
                let label = if has_value { super::find_label(&def.key, &st.value) } else { Command::FindByValue.info().name.to_owned() };
                MenuEntry::item(label, move |_, cx| {
                    this.update(cx, |e, cx| {
                        e.select(p, cx);
                        cx.emit(EditorEvent::Run(Command::FindByValue));
                    });
                })
                .disabled(super::find_reason(true, has_value))
            };
            let mut menu = vec![find];
            menu.extend(self.restore_entries(p, cx));
            row = row.selected(self.selected == Some(p)).on_select(move |_, cx| this.update(cx, |e, cx| e.select(p, cx))).menu(menu);
            if bare {
                row = row.bare();
            }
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
        // The value before this session's change, struck through ("(empty)" when there was none).
        if let Some(was) = &st.was {
            let this = cx.entity();
            // A colour's old value is a chip and its hex, not the stored "r g b a".
            row = match self.widgets.get(&p) {
                Some(Widget::Color(_)) if !was.trim().is_empty() => row.changed_color(super::values::color_rgba(was), def.show_alpha),
                _ => row.changed(form::shown_value(was)),
            }
            .on_undo(move |window, cx| this.update(cx, |e, cx| e.undo_row(p, window, cx)));
        } else if st.overrides() {
            let this = cx.entity();
            row = row
                .parent_value(form::shown_value(st.parent.as_deref().unwrap_or_default()))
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
            Some(Widget::Text(input)) => row.editor_element(TextField::new(input).quiet().mono().locked(self.stock.is_some()).accessible_name(def.label.clone())),
            Some(Widget::File(f)) => row.editor(f).no_strike(),
            Some(Widget::Suggest(f)) => row.editor(f),
            // Inset so the swatches line up with the heading, as a label would (its 12 px, less the list's own 4).
            Some(Widget::Slots(f)) => row.editor_element(vstack().pad_x(Space::S2).child(f.clone())).no_strike().tall().wide().own_hover(),
            Some(Widget::Toggle(_)) | None => {
                let this = cx.entity();
                let mut toggle =
                    Checkbox::new(("toggle", p), toggle_label(&st.value), on).switch().mono().accessible_name(def.label.clone());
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

    /// The row menu's restore entries for property `p`, after a separator: undo its change, naming what it was, or give
    /// it back to its parent, naming the parent's value. One per property, so a vector's parts are restored one at a
    /// time. None on a shipped asset or a row the deffile disables.
    fn restore_entries(&self, p: usize, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let (Some(prop), Some(st)) = (self.form.props.get(p), self.states.get(p)) else { return Vec::new() };
        if self.stock.is_some() || st.disabled {
            return Vec::new();
        }
        let name = super::parts::part_name(&prop.def);
        let toggle = prop.def.kind == PropertyKind::Toggle;
        let shown = |v: &str| if toggle { toggle_label(v).to_owned() } else { v.to_owned() };
        let mut out = Vec::new();
        if let Some(was) = &st.was {
            let this = cx.entity();
            out.push(MenuEntry::item(form::undo_entry(&name, &shown(was)), move |window, cx| {
                this.update(cx, |e, cx| e.undo_row(p, window, cx))
            }));
        } else if st.overrides() {
            let this = cx.entity();
            let parent = shown(st.parent.as_deref().unwrap_or_default());
            out.push(MenuEntry::item(form::parent_entry(&name, &parent), move |window, cx| {
                this.update(cx, |e, cx| e.use_parent(p, window, cx))
            }));
        }
        if !out.is_empty() {
            out.insert(0, MenuEntry::Separator);
        }
        out
    }

    /// A row of the flag grid: up to three plain toggles side by side, each a cell with a row's states.
    fn flags_row(&mut self, props: &[usize], window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(&first) = props.first() else { return hstack().into_any_element() };
        let mut grid = FlagGrid::new(("flags", first)).columns(deck::FLAGS_PER_ROW);
        for &p in props {
            grid = grid.child(self.flag_cell(p, window, cx));
        }
        vstack().pad_x(Space::S1).pad_y(Space::S0_5).child(grid).into_any_element()
    }

    /// Toggle `p` as a flag cell: what a property row says of it (its tooltip, where the value comes from, a change
    /// with ↶, a parent override with ↑, a problem, why it can't be edited, the selection and its menu), with a switch
    /// at its end.
    fn flag_cell(&mut self, p: usize, window: &mut Window, cx: &mut Context<Self>) -> FlagCell {
        self.ensure_widget(p, window, cx);
        let def = &self.form.props[p].def;
        let st = &self.states[p];
        let this = cx.entity();
        let find = {
            let this = this.clone();
            let has_value = !st.value.trim().is_empty();
            let label = if has_value { super::find_label(&def.key, &st.value) } else { Command::FindByValue.info().name.to_owned() };
            MenuEntry::item(label, move |_, cx| {
                this.update(cx, |e, cx| {
                    e.select(p, cx);
                    cx.emit(EditorEvent::Run(Command::FindByValue));
                });
            })
            .disabled(super::find_reason(true, has_value))
        };
        let mut cell = FlagCell::new(("flag", p), def.label.clone(), st.value == "1")
            .tip(def.key.clone(), def.description.clone(), def.default.clone())
            .tip_note(form::extension_note(def).unwrap_or_default())
            .inherited(st.inherited() && !st.own)
            .problem(st.problem.clone())
            .selected(self.selected == Some(p))
            .on_select({
                let this = this.clone();
                move |_, cx| this.update(cx, |e, cx| e.select(p, cx))
            })
            .menu(std::iter::once(find).chain(self.restore_entries(p, cx)).collect());
        if let Some(Widget::Toggle(handle)) = self.widgets.get(&p) {
            cell = cell.focus_handle(handle.clone());
        }
        if let Some(was) = &st.was {
            let this = this.clone();
            cell = cell
                .changed(toggle_label(was))
                .on_undo(move |window, cx| this.update(cx, |e, cx| e.undo_row(p, window, cx)));
        } else if st.overrides() {
            let this = this.clone();
            let parent = st.parent.as_deref().map(toggle_label).unwrap_or_default();
            cell = cell
                .parent_value(parent)
                .on_use_parent(move |window, cx| this.update(cx, |e, cx| e.use_parent(p, window, cx)));
        }
        if self.stock.is_some() {
            cell.read_only(self.disabled_text())
        } else if st.disabled {
            let hint = cx.entity();
            cell.disabled(self.disabled_reason(p))
                .on_hint(move |window, cx| hint.update(cx, |e, cx| e.find_enabler(p, window, cx)))
        } else {
            cell.on_toggle(move |checked, window, cx| {
                this.update(cx, |e, cx| e.write(p, Some(toggle_stored(checked).to_owned()), false, window, cx));
            })
        }
    }

    /// The LODs section's falloff: the share of triangles each LOD keeps, as steps, read from the values now.
    fn lod_curve_card(&self) -> AnyElement {
        let points = deck::lod_curve(&self.form, &self.states);
        let summary = deck::curve_summary(&points);
        let shares: Vec<f32> = points.iter().map(|(_, share)| *share).collect();
        let plot = Plot::new(LOD_PLOT_HEIGHT, move |w, h| {
            let (points, dots) = deck::curve_steps(&shares, w, h);
            let dots = dots.into_iter().map(|centre| PlotDot { centre, radius: LOD_DOT_RADIUS, picked: false }).collect();
            vec![PlotLine { tone: PlotTone::Accent, points, dots }]
        })
        .grid_lines(3)
        .fill_under(true);
        vstack()
            .pad_x(Space::S1)
            .pad_y(Space::S1_5)
            .child(SectionCard::new("lod-curve", "LOD falloff").inset().detail(summary).child(plot))
            .into_any_element()
    }

    /// A row of LOD cards: up to three sibling LODs side by side, each a third of the row whatever the row holds.
    fn lod_row(&mut self, cards: &[LodCard], window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(first) = cards.first().and_then(|c| c.props.first()).copied() else {
            return hstack().into_any_element();
        };
        let mut row = CardRow::new(("lod-row", first));
        for card in cards {
            row = row.child(self.lod_card(card, window, cx));
        }
        // A last row that isn't full keeps its empty columns, so its cards line up under those above.
        for _ in cards.len()..deck::CARDS_PER_ROW {
            row = row.child(hstack());
        }
        vstack().pad_x(Space::S1).pad_y(Space::S1_5).child(row).into_any_element()
    }

    /// One LOD as an inset card: its title, what it keeps when it is generated, and its rows stacked.
    fn lod_card(&mut self, card: &LodCard, window: &mut Window, cx: &mut Context<Self>) -> SectionCard {
        let id = card.props.first().copied().unwrap_or_default();
        let mut out = SectionCard::new(("lod-card", id), card.title.clone())
            .inset()
            .detail(deck::card_detail(&self.form, &self.states, card))
            .pad(Space::S2)
            .gap(Space::S1);
        for &p in &card.props {
            out = out.child(self.card_row(p, window, cx));
        }
        out
    }

    /// Property `p` in a LOD card, where there is no room for a label column: a toggle is a flag cell; anything else
    /// is its label as a caption over its row without one (the row keeps its marks, ↶ and menu).
    fn card_row(&mut self, p: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let def = &self.form.props[p].def;
        if def.kind == PropertyKind::Toggle {
            let cell = self.flag_cell(p, window, cx);
            return hstack().child(cell).into_any_element();
        }
        let (label, key) = (def.label.clone(), def.key.clone());
        let caption = text(Text::Caption, label).fg(Fg::Muted).truncate().tooltip(key);
        vstack()
            .child(hstack().pad_x(Space::S1).child(caption))
            .child(self.prop_row_as(p, true, window, cx))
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

    /// A vector's components on one row (AP-PROP-73): one capsule of parts, each labelled X/Y/Z/W or the deffile's
    /// names beside its box.
    fn vector_row(&mut self, parts: &[usize], window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        for &p in parts {
            self.ensure_widget(p, window, cx);
        }
        let column = self.label_column(window);
        let Some(&first) = parts.first() else { return hstack().into_any_element() };
        let def = &self.form.props[first].def;
        let title = def.vector_title.clone().unwrap_or_else(|| def.label.clone());
        let mut boxes = FieldGroup::new(("vector-group", first), title.clone());
        let mut problems = Vec::new();
        let mut was = Vec::new();
        // A range's two ends (bounds.rs) read Minimum and Maximum; an inverted one is its minimum's problem (compute).
        for &p in parts {
            let d = &self.form.props[p].def;
            let st = &self.states[p];
            let part = match super::bounds::part_label(d) {
                Some(bound) => bound.to_owned(),
                None => super::parts::clean_part_label(d.vector_part.as_deref().unwrap_or(&d.label)),
            };
            if let Some(problem) = &st.problem {
                problems.push(format!("{part}: {problem}"));
            }
            if let Some(w) = &st.was {
                was.push(format!("{part} {}", form::shown_value(w)));
            }
            if let Some(Widget::Number(f)) = self.widgets.get(&p) {
                boxes = boxes.part(part, f.clone());
            }
        }
        // Each part puts itself back on its own from the row's menu, naming its old value.
        let menu: Vec<MenuEntry> = parts.iter().flat_map(|&p| self.restore_entries(p, cx)).filter(|e| !matches!(e, MenuEntry::Separator)).collect();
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
            .menu(menu)
            .editor_element(boxes);
        // A jump to any of its parts lands on the vector's row.
        if let Some(pulse) = parts.iter().find_map(|&p| self.row_flash(p)) {
            row = row.flash(pulse);
        }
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
        vstack().pad_x(Space::S1).pad_y(Space::S2_5).child(matrix).into_any_element()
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
        // A narrowed view found nothing for the query: offer every property, the query kept (Esc from the row it lands
        // on comes back to the filter).
        let offer = self.stock.is_none().then(|| form::search_all_offer(self.view, self.surface_on(), &self.query, self.deck.len())).flatten();
        if let Some(message) = offer {
            let this = cx.entity();
            let button = Button::new("search-all", "Search all properties")
                .icon(Icon::Search)
                .size(ControlSize::Compact)
                .tooltip("Show every property that matches, keeping the filter text")
                .on_click(move |_, window, cx| this.update(cx, |e, cx| e.search_all(window, cx)));
            return vstack()
                .fill()
                .pad(Space::S6)
                .child(EmptyState::new("no-matches", "No matches here").message(message).action(button))
                .into_any_element();
        }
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

/// The hairline between an xanim's editor and its properties panel, laid over their seam (it takes no width) and
/// saved by this splitter alone (AP-SHELL-27).
pub(crate) fn right_splitter(fit: layout::Fit) -> AnyElement {
    let body = fit.editor + layout::HANDLE + fit.right;
    let (min, max) = layout::right_limits(body);
    titanium::workspace::seam(
        Splitter::new("right-split", Edge::Trailing, fit.right, min, max)
            .hairline()
            .label("Resize the properties panel")
            .on_resize(|w, _, cx| crate::preview::drag_right(w, cx)),
    )
    .into_any_element()
}

impl Render for AssetEditor {
    #[allow(clippy::too_many_lines, reason = "the editor's frame: layout, the key scope and the panes in one place")]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // ── Layout (chrome/layout.rs): an xanim's properties panel on the right, and how wide everything is ──
        let size = window.bounds().size;
        let contents = self.right_contents(f32::from(size.width), cx);
        let fit = crate::chrome::fit_now(f32::from(size.width), contents != Right::Hidden, cx);
        let body_cell = crate::preview::body_cell(cx);
        // ── end Layout ──
        // ── The xanim editor (anim_panel/): the notetracks dock under the header, the properties beside it or behind a
        // switch; its preview stays in the left column ──
        let anim = if self.is_anim_tab() {
            let anim_header = self.header_element(window, cx);
            let panel_at = (contents == Right::Properties).then(|| (fit.right, Some(right_splitter(fit))));
            self.anim_layout(anim_header, panel_at, body_cell.as_ref().map(|c| titanium::workspace::measure(c).into_any_element()), window, cx)
        } else {
            None
        };
        // The keyboard moved into another row (Tab, a click in its editor): that row is the selected one.
        let focused = self.focused_prop(window, cx);
        if focused != self.last_focus {
            self.last_focus = focused;
            if focused.is_some() {
                self.selected = focused;
            }
        }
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
                } else if !escape_this.update(cx, |e, cx| e.revert_typing(window, cx) || e.escape_to_filter(window, cx)) {
                    cx.propagate();
                }
            })
            .on_action(move |_: &InputMoveDown, window, cx| {
                down_this.update(cx, |e, cx| {
                    if e.filter.read(cx).focus_handle(cx).is_focused(window) {
                        // Esc from the rows comes back here while a query stands.
                        e.narrow.back_to_filter = !e.query.is_empty();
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
                // Switches and other non-text controls receive a raw key, without InputEscape.
                if k.key == "escape" && !k.modifiers.modified()
                    && keys_this.update(cx, |e, cx| e.escape_to_filter(window, cx))
                {
                    cx.stop_propagation();
                    return;
                }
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
        let body = body_cell.as_ref().map(titanium::workspace::measure);
        scope.child(
            hstack()
                .fill()
                .child(Card::new().flat().grow().child(self.header_view.clone()).child(cached_grow(&self.form_view)))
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
    fn ap_edt_18_only_a_changed_or_problems_tab_with_something_in_it_is_marked() {
        assert_eq!(view_intent(View::Changed, 3), Some(Intent::Caution));
        assert_eq!(view_intent(View::Problems, 1), Some(Intent::Danger));
        assert_eq!(view_intent(View::Changed, 0), None);
        assert_eq!(view_intent(View::Problems, 0), None);
        for view in [View::All, View::Set, View::Overrides] {
            assert_eq!(view_intent(view, 12), None, "{view:?}");
        }
    }

    #[test]
    fn ap_edt_09_opened_from_words() {
        assert_eq!(OPENED_FROM, "· opened from");
    }

    #[test]
    fn ap_brw_25_find_assets_with_this_value_needs_a_property_and_a_value() {
        use super::super::{find_label, find_reason};
        assert_eq!(find_reason(false, false), Some("Click a property first"));
        assert_eq!(find_reason(true, false), Some("The selected property has no value to look for"));
        assert_eq!(find_reason(true, true), None);
        assert_eq!(find_label("damage", "30"), "Find assets with damage = 30");
        let long = find_label("fireSound", "wpn_an94_fire_plr_with_a_very_long_alias_name");
        assert_eq!(long, "Find assets with fireSound = wpn_an94_fire_plr_with_a_very_lo…");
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
