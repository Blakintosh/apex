//! The xanim editor (C# `AssetEditorViewModel.Anim`/`.Panel`, `AnimPropertiesView`, AP-ANIM): the notetracks dock
//! under the asset's header, taking the editor's room, and the properties beside it when there is room (else a
//! Notetracks / Properties switch). The preview stays in the left column's Preview row, as every asset's does; while
//! that preview shows something else (the lock, another subject, off) a line says so and offers Show this animation.
//! The panel's cards are the form's sections less the notetrack ones; its All / Changed / Problems count the panel
//! only; ⌕ (or Ctrl+F) filters it. Values edit through the editor's own widgets.
//!
//! A child of `editor` (by path), so it draws the editor's rows directly.

pub(super) mod cards;

use std::collections::HashSet;

use titanium::actions::{Focusable as _, InputEscape};
use titanium::prelude::*;

use super::AssetEditor;
use super::form::{Line, View};
use super::notetracks::Dock;
use super::widgets::Widget;
use crate::chrome::layout::{self, AnimBody};

/// The switch's words, in its order (Notetracks first).
const SWITCH_LABELS: [&str; 2] = ["Notetracks", "Properties"];
/// The switch's accessible name.
const SWITCH_NAME: &str = "Show the notetracks or the properties";
/// Beside the switch while Properties is chosen: adds a note at the playhead, on the notetracks.
const ADD_NOTE: &str = "Add note";
const ADD_NOTE_TIP: &str = "Add a note at the playhead (Insert in the notetracks)";

/// What the xanim editor keeps besides the editor's own state.
pub(super) struct AnimUi {
    pub dock: Entity<Dock>,
    /// Folded cards, by section.
    folded: HashSet<usize>,
    /// The filter box was opened (⌕ or Ctrl+F) and hasn't been closed.
    filter_open: bool,
    /// The cards drawn last, by section (the list is reset when they change).
    shown: Vec<usize>,
    list: FlowListState,
    /// Where the switch stands when the editor is too narrow for both: `Some(true)` for Properties. The user's choice
    /// for this tab, else the first settled default (Notetracks when the clip has notes, else Properties).
    properties: Option<bool>,
    panel_focus: titanium::actions::FocusHandle,
    /// The hands the preview draws for the empty Model field, and where they came from.
    pub(super) hint: Option<(String, String)>,
    /// The hint the Model field is showing as its placeholder.
    pub(super) shown_hint: Option<String>,
    /// The preview hub moved (a load finished, the lock or the subject changed): the hint and the banner may have.
    _hub_follows: Option<Subscription>,
    /// The dock is a cached view (views.rs): it redraws whenever the editor is notified.
    _dock_follows: Subscription,
}

/// The switch's default before the user picks (the proposal's layout contract): Notetracks when the clip has notes,
/// in the GDT or exported; Properties when it has none. `None` while that isn't known yet (the clip still loading, no
/// GDT notes): the notetracks show meanwhile and the default settles once.
fn default_properties(gdt_notes: bool, export_notes: bool, clip_known: bool) -> Option<bool> {
    if gdt_notes || export_notes {
        Some(false)
    } else if clip_known {
        Some(true)
    } else {
        None
    }
}

impl AssetEditor {
    pub(crate) fn is_anim_tab(&self) -> bool {
        self.is_anim()
    }

    fn is_anim(&self) -> bool {
        self.stock.is_none() && self.header.kind.eq_ignore_ascii_case("xanim")
    }

    /// The properties panel's focus handle, once the xanim layout has been drawn (F6 lands there, AP-WIN-17).
    pub(super) fn anim_panel_focus(&self) -> Option<titanium::actions::FocusHandle> {
        self.anim.as_ref().map(|ui| ui.panel_focus.clone())
    }

    /// The store moved: the dock follows (once this update is done, so it can read the editor).
    pub(super) fn anim_refreshed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ui) = &self.anim {
            let dock = ui.dock.clone();
            window.defer(cx, move |window, cx| dock.update(cx, |d, cx| d.sync(window, cx)));
        }
    }

    /// The preview finished a load: the Model field's hint follows the hands it now draws.
    fn hands_hint_moved(&mut self, cx: &mut Context<Self>) {
        let now = crate::preview::hands_in_use(self.id, cx);
        let Some(model) = self.form.find("previewModel") else { return };
        let empty = self.states[model].value.trim().is_empty();
        let Some(ui) = &mut self.anim else { return };
        if ui.hint == now {
            return;
        }
        ui.hint = now;
        // The field's placeholder is fixed when it is made: a new hint on an empty field makes it again.
        if empty && ui.hint.as_ref().map(|h| &h.0) != ui.shown_hint.as_ref() {
            self.widgets.remove(&model);
        }
        cx.notify();
    }

    /// The hint for property `p` when it is the empty Model field: the hands in use and where they came from.
    pub(super) fn model_hint(&self, p: usize) -> Option<(String, String)> {
        let ui = self.anim.as_ref()?;
        let empty_model = self.form.props[p].def.key.eq_ignore_ascii_case("previewModel") && self.states[p].value.trim().is_empty();
        empty_model.then(|| ui.hint.clone()).flatten()
    }

    /// Ctrl+F in the xanim editor: the panel's box opens (AP-ANIM-06), on the Properties side of the switch.
    pub(super) fn anim_open_filter(&mut self, cx: &mut Context<Self>) {
        if let Some(ui) = &mut self.anim {
            ui.filter_open = true;
            ui.properties = Some(true);
            cx.notify();
        }
    }

    /// The switch moved (or a jump moved it): Properties or Notetracks, remembered for this tab.
    pub(super) fn set_anim_properties(&mut self, properties: bool, cx: &mut Context<Self>) {
        if let Some(ui) = &mut self.anim
            && ui.properties != Some(properties)
        {
            ui.properties = Some(properties);
            cx.notify();
        }
    }

    /// A palette jump or an undo landing on property `i` (AP-ANIM-09, AP-NOTE-32): a note's row in the dock, else its
    /// card opened and brought into view; the switch turns to the side that holds it.
    pub(super) fn anim_reveal(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(ui) = &mut self.anim else { return };
        let key = self.form.props[i].def.key.clone();
        if ap_audio::notes::is_notetrack_key(&key.to_ascii_lowercase()) {
            ui.properties = Some(false);
            ui.dock.update(cx, |d, cx| d.reveal_property(&key.to_ascii_lowercase(), cx));
            cx.notify();
            return;
        }
        ui.properties = Some(true);
        let section = self.form.props[i].section;
        ui.folded.remove(&section);
        if let Some(at) = ui.shown.iter().position(|s| *s == section) {
            ui.list.reveal(at);
        }
        cx.notify();
    }

    /// A slot can have a default frame without an assigned action.
    fn has_gdt_notes(&self) -> bool {
        self.form
            .props
            .iter()
            .zip(&self.states)
            .any(|(p, st)| {
                let key = p.def.key.to_ascii_lowercase();
                key.ends_with("action") && ap_audio::notes::is_notetrack_key(&key) && !matches!(st.value.trim(), "" | "None")
            })
    }

    /// Settles the switch's default once it is known (`default_properties`).
    fn settle_switch(&mut self, cx: &App) {
        if self.anim.as_ref().is_none_or(|ui| ui.properties.is_some()) {
            return;
        }
        let pane = crate::preview::notes::anim_pane(self.id, cx);
        let (export, loaded) = pane.map_or((false, true), |p| {
            let p = p.read(cx);
            (!p.export_notes().is_empty(), p.anim_view().is_some())
        });
        let settled = default_properties(self.has_gdt_notes(), export, loaded);
        if let Some(ui) = &mut self.anim {
            ui.properties = settled;
        }
    }

    /// The xanim layout (AP-ANIM-01, -12), or `None` for any other asset: the header, a line while the preview shows
    /// something else, the switch when both don't fit, then the notetracks dock (or the properties) taking the rest;
    /// `panel_at` puts the properties beside them, as wide as the right column is fitted, behind its splitter.
    pub(super) fn anim_layout(
        &mut self,
        header: AnyElement,
        panel_at: Option<(f32, Option<AnyElement>)>,
        measure: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.is_anim() {
            return None;
        }
        if self.anim.is_none() {
            let weak = cx.entity().downgrade();
            let id = self.id;
            let dock = cx.new(|cx| Dock::new(weak, id, cx));
            let me = cx.entity();
            let dock_follows = dock.update(cx, |_, cx| cx.observe(&me, |_, _, cx| cx.notify()));
            let folded = (0..self.form.sections.len()).filter(|&s| cards::starts_folded(&self.form, &self.states, s)).collect();
            self.anim = Some(AnimUi {
                dock: dock.clone(),
                folded,
                filter_open: false,
                shown: Vec::new(),
                list: FlowListState::new(0),
                properties: None,
                panel_focus: cx.focus_handle(),
                hint: None,
                shown_hint: None,
                _hub_follows: crate::preview::hub(cx).map(|hub| {
                    cx.observe(&hub, |e: &mut AssetEditor, _, cx| {
                        e.hands_hint_moved(cx);
                        // The banner follows the lock, the subject and the preview's on/off.
                        cx.notify();
                    })
                }),
                _dock_follows: dock_follows,
            });
            window.defer(cx, move |window, cx| dock.update(cx, |d, cx| d.sync(window, cx)));
        }
        self.settle_switch(cx);
        let panel_on = self.anim_panel_on(cx);
        let ui = self.anim.as_ref()?;
        let dock = ui.dock.clone();
        let body = layout::anim_body(panel_on, panel_at.is_some(), ui.properties == Some(true));
        // While the preview shows something else, the editor says so and offers the way back (the proposal's dense
        // clips section): the lock or the picker is the user's, so nothing moves by itself.
        let banner = crate::preview::anim_hidden(self.id, cx).map(|why| {
            let id = self.id;
            hstack()
                .gap(Space::S2)
                .pad_x(Space::S3)
                .pad_y(Space::S1)
                .align(Align::Center)
                .child(Glyph::new(Icon::Lock, None, why.clone()))
                .child(text(Text::Body, why).fg(Fg::Muted).truncate())
                .child(spacer())
                .child(
                    Button::new("anim-show-this", crate::preview::SHOW_THIS_ANIMATION)
                        .size(ControlSize::Compact)
                        .on_click(move |_, window, cx| crate::preview::show_anim(id, window, cx)),
                )
        });
        let switch = match body {
            AnimBody::Switched(properties) => {
                let (pick, add) = (cx.entity(), cx.entity());
                let labels = SWITCH_LABELS.iter().map(|l| SharedString::from(*l)).collect();
                let segmented = Segmented::new("anim-switch", SWITCH_NAME, labels, usize::from(properties))
                    .compact()
                    .on_pick(move |i, _, cx| pick.update(cx, |e, cx| e.set_anim_properties(i == 1, cx)));
                // On the Properties side the notetracks' own Add is out of sight: it is here instead.
                let add_note = properties.then(|| {
                    Button::new("anim-add-note", ADD_NOTE).size(ControlSize::Compact).tooltip(ADD_NOTE_TIP).on_click(move |_, window, cx| {
                        let dock = add.update(cx, |e, cx| {
                            e.set_anim_properties(false, cx);
                            e.anim.as_ref().map(|ui| ui.dock.clone())
                        });
                        if let Some(dock) = dock {
                            dock.update(cx, |d, cx| d.add_at_playhead(window, cx));
                        }
                    })
                });
                Some(hstack().gap(Space::S2).pad_x(Space::S3).pad_y(Space::S1).align(Align::Center).child(segmented).child(spacer()).children(add_note))
            }
            AnimBody::Both | AnimBody::Notetracks => None,
        };
        let main = match body {
            AnimBody::Switched(true) => Card::new().flat().grow().child(cached_grow(&self.panel_view)),
            _ => Card::new().flat().grow().child(cached_grow(&dock)),
        };
        // The properties panel is the right column (AP-SHELL-26) while both fit: as wide as the column is fitted,
        // behind its hairline splitter. A cached view of its own (views.rs): a press in the dock reuses it.
        let (split, panel) = match panel_at {
            Some((width, split)) => (split, Some(SizedPane::new(width).child(Card::new().flat().grow().child(cached_grow(&self.panel_view))))),
            None => (None, None),
        };
        let column = vstack()
            .grow()
            .child(Card::new().flat().child(header))
            .children(banner.map(|b| Card::new().flat().child(b)))
            .children(switch.map(|s| Card::new().flat().child(s)))
            .child(main);
        Some(hstack().fill().child(column).children(split).children(panel).children(measure).into_any_element())
    }

    // ── The panel ────────────────────────────────────────────────────────────────────────────────────────────────

    /// The panel, drawn by its cached view (views.rs).
    pub(in crate::editor) fn panel_piece(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.is_anim() || self.anim.is_none() {
            return vstack().into_any_element();
        }
        self.panel(window, cx)
    }

    fn panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Focus in a card's row makes it the selected property (AP-ANIM-08).
        if let Some(p) = self.focused_prop(window, cx)
            && !ap_audio::notes::is_notetrack_key(&self.form.props[p].def.key.to_ascii_lowercase())
        {
            self.selected = Some(p);
        }
        let counts = cards::counts(&self.form, &self.states);
        let list = cards::cards(&self.form, &self.lines);
        let filter_focused = self.filter.read(cx).focus_handle(cx).is_focused(window);
        let empty_filter = self.filter.read(cx).value().is_empty();
        let Some(ui) = self.anim.as_mut() else { return vstack().into_any_element() };
        if !filter_focused && empty_filter {
            ui.filter_open &= filter_focused;
        }
        let show_filter = ui.filter_open || filter_focused || !empty_filter;
        let shown: Vec<usize> = list.iter().map(|(s, _)| *s).collect();
        if shown != ui.shown {
            ui.list.reset(shown.len());
            ui.shown = shown;
        }
        let panel_focus = ui.panel_focus.clone();
        let tab = |id: &'static str, label: String, intent: Intent, faint: bool, view: View, current: View, this: Entity<AssetEditor>| {
            FilterChip::new(id, label, intent).faint(faint).active(view == current).on_toggle(move |_, cx| this.update(cx, |e, cx| e.set_view(view, cx)))
        };
        let this = cx.entity();
        let problems_intent = if counts.problems > 0 { Intent::Danger } else { Intent::Accent };
        let filter_this = cx.entity();
        let tabs = hstack()
            .gap(Space::S1)
            .pad_x(Space::S2)
            .pad_y(Space::S1)
            .align(Align::Center)
            .child(tab("panel-all", format!("All {}", counts.shown), Intent::Accent, false, View::All, self.view, this.clone()))
            .child(tab("panel-changed", format!("Changed {}", counts.changed), Intent::Caution, false, View::Changed, self.view, this.clone()))
            .child(tab("panel-problems", format!("Problems {}", counts.problems), problems_intent, counts.problems == 0, View::Problems, self.view, this.clone()));
        let search = IconButton::new("panel-filter", Icon::Search, if empty_filter { "Filter properties (Ctrl+F)" } else { "Filter properties (Ctrl+F): filtering" })
            .on_click(move |_, window, cx| {
                filter_this.update(cx, |e, cx| {
                    e.anim_open_filter(cx);
                    e.focus_filter(window, cx);
                })
            });
        let filter = show_filter.then(|| hstack().pad_x(Space::S2).pad_y(Space::S1).child(SearchField::new(&self.filter).shortcut("Ctrl F").width(Width::FieldMedium)));
        let body = if list.is_empty() {
            let all = cx.entity();
            vstack()
                .pad(Space::S4)
                .gap(Space::S2)
                .align(Align::Center)
                .child(text(Text::Body, super::form::empty_text(self.view, &self.query, 0)).fg(Fg::Subtle))
                .child(Button::new("panel-view-all", "View all").size(ControlSize::Compact).on_click(move |_, window, cx| {
                    all.update(cx, |e, cx| {
                        e.filter.update(cx, |i, cx| i.set_value("", window, cx));
                        e.filter_task = None;
                        e.query.clear();
                        e.view = View::All;
                        e.relist(cx);
                    })
                }))
                .into_any_element()
        } else {
            let this = cx.entity();
            let state = &self.anim.as_ref().map(|u| u.list.clone());
            match state {
                Some(state) => FlowList::new("anim-cards", "Properties", state, move |i, window, cx| this.update(cx, |e, cx| e.card(i, window, cx)))
                    .into_any_element(),
                None => vstack().into_any_element(),
            }
        };
        let esc = cx.entity();
        key_scope("AnimProperties", &panel_focus)
            .on_action(move |_: &InputEscape, window, cx| {
                // Esc clears the box; on an empty box it closes it (AP-ANIM-06).
                let handled = esc.update(cx, |e, cx| {
                    if !e.filter.read(cx).focus_handle(cx).is_focused(window) || !e.filter.read(cx).value().is_empty() {
                        return false;
                    }
                    if let Some(ui) = &mut e.anim {
                        ui.filter_open = false;
                    }
                    e.focus.focus(window, cx);
                    cx.notify();
                    true
                });
                if !handled {
                    cx.propagate();
                }
            })
            .child(
                vstack()
                    .fill()
                    .child(hstack().pad_x(Space::S3).pad_y(Space::S1).align(Align::Center).child(text(Text::Subhead, "Properties")).child(spacer()).child(search))
                    .child(tabs)
                    .children(filter)
                    .child(divider())
                    .child(vstack().grow().child(body)),
            )
            .into_any_element()
    }

    /// Card `i` of the panel (AP-ANIM-03, -07).
    fn card(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let list = cards::cards(&self.form, &self.lines);
        let Some((section, lines)) = list.get(i).cloned() else { return hstack().into_any_element() };
        let folded = self.anim.as_ref().is_some_and(|u| u.folded.contains(&section));
        let name = self.form.sections[section].name.clone();
        let this = cx.entity();
        // One row: the title, its field count beside it and what it holds at the right (tweak 8, round 1).
        let fields = cards::row_count(&lines);
        let header = CollapsibleHeader::new(("anim-card", section), name)
            .count(format!("{fields} {}", if fields == 1 { "field" } else { "fields" }))
            .status(cards::summary(&self.form, &self.states, section))
            .open(!folded)
            .on_toggle(move |_, cx| {
                this.update(cx, |e, cx| {
                    if let Some(ui) = &mut e.anim
                        && !ui.folded.remove(&section)
                    {
                        ui.folded.insert(section);
                    }
                    cx.notify();
                })
            });
        // No box per section: the header, its rows straight under it, and a hairline before the next section.
        let mut card = vstack().child(header);
        if !folded {
            let mut rows = vstack().pad_x(Space::S3).pad_y(Space::S2).gap(Space::S2);
            for line in lines {
                match line {
                    Line::Prop(p) => rows = rows.child(self.panel_row(p, window, cx)),
                    Line::Vector(parts) => {
                        for p in parts {
                            rows = rows.child(self.panel_row(p, window, cx));
                        }
                    }
                    Line::Subgroup(t) => rows = rows.child(FormSubheading::new(t)),
                    // Deffile button groups show as their buttons (AP-ANIM-07).
                    Line::Buttons(g) => rows = rows.child(self.buttons_row(g, window, cx)),
                    Line::Matrix(_) | Line::Section(_) | Line::Off(_) | Line::Notice(..) => {}
                }
            }
            card = card.child(rows);
        }
        card.child(divider()).into_any_element()
    }

    /// A row of a card (AP-ANIM-07): a switch is its knob and label on one line; any other value is its label above
    /// its editor. Each has its change mark and ↶, and ⚠ with its problem; a rule-disabled row is dimmed.
    fn panel_row(&mut self, p: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_widget(p, window, cx);
        let st = self.states[p].clone();
        let def = self.form.props[p].def.clone();
        let mark = st.was.is_some().then(|| Dot::new(("panel-changed", p), Intent::Caution, "Changed this session"));
        let undo = st.was.clone().map(|was| {
            let this = cx.entity();
            IconButton::new(("panel-undo", p), Icon::Undo, format!("Undo this change (was {was})"))
                .on_click(move |_, window, cx| this.update(cx, |e, cx| e.undo_row(p, window, cx)))
        });
        let warn = st.problem.clone().map(|pr| Glyph::new(Icon::Warning, Some(Intent::Danger), pr));
        // An empty Model field says which hands the preview draws, and where they came from.
        let via = self.model_hint(p).map(|(_, via)| Badge::new(via));
        let label_fg = if st.disabled { Fg::Subtle } else { Fg::Muted };
        let editor: AnyElement = match self.widgets.get(&p) {
            Some(Widget::Number(f)) => f.clone().into_any_element(),
            Some(Widget::Choice(f, _)) => f.clone().into_any_element(),
            Some(Widget::Ref(f)) => f.clone().into_any_element(),
            Some(Widget::Color(f)) => f.clone().into_any_element(),
            Some(Widget::Lines(f, _)) => f.clone().into_any_element(),
            Some(Widget::Text(f)) => TextField::new(f).mono().into_any_element(),
            Some(Widget::File(f)) => f.clone().into_any_element(),
            Some(Widget::Suggest(f)) => f.clone().into_any_element(),
            Some(Widget::Slots(f)) => f.clone().into_any_element(),
            Some(Widget::Toggle(_)) | None => {
                let on = st.value == "1";
                let this = cx.entity();
                let mut toggle = Checkbox::new(("panel-toggle", p), def.label.clone(), on);
                toggle = if st.disabled {
                    toggle.disabled(self.disabled_text())
                } else {
                    toggle.on_toggle(move |checked, window, cx| {
                        this.update(cx, |e, cx| e.write(p, Some(if checked { "1" } else { "0" }.to_owned()), false, window, cx))
                    })
                };
                return hstack()
                    .gap(Space::S1)
                    .align(Align::Center)
                    .children(mark)
                    .child(hstack().grow().child(toggle))
                    .children(undo)
                    .children(warn)
                    .into_any_element();
            }
        };
        vstack()
            .gap(Space::S1)
            .pad_y(Space::S0_5)
            .child(
                hstack()
                    .gap(Space::S1)
                    .align(Align::Center)
                    .children(mark)
                    .child(text(Text::Caption, def.label.clone()).fg(label_fg).truncate().tooltip(format!("{}\n{}", def.key, def.description)))
                    .children(via)
                    .child(spacer())
                    .children(undo)
                    .children(warn),
            )
            .child(editor)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::default_properties;

    #[test]
    fn the_switch_opens_on_notetracks_when_the_clip_has_notes_else_properties() {
        // (gdt notes, exported notes, clip known)
        assert_eq!(default_properties(true, false, false), Some(false), "GDT notes settle it before the clip loads");
        assert_eq!(default_properties(false, true, true), Some(false));
        assert_eq!(default_properties(false, false, true), Some(true));
        // Not known yet: undecided, so nothing flips once it is (the notetracks show meanwhile).
        assert_eq!(default_properties(false, false, false), None);
    }
}
