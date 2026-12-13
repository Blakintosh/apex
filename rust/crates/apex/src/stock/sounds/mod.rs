//! The Stock sounds card (AP-SND-14..24, C# `StockSoundsViewModel`): every alias of every shipped sound bank, searched
//! and heard, kept out of the Explorer's search. A list that loads as it scrolls, filters (name, zone, language,
//! storage, has audio, each zone), a details pane that shows the alias definition read-only, Play and Stop through the
//! app's one sound output, the variants, and Create local copy. Aliases are never edited here.

pub mod model;

use std::sync::Arc;
use std::time::Duration;

use ap_audio::output::NotetrackAudio as _;
use ap_audio::SoundHandle;
use ap_stock::{StockBackend as _, StockError, StockSoundDef, StockSoundItem, StockSoundPage, StockSoundPreview, StockSoundQuery};
use futures::StreamExt as _;
use titanium::prelude::*;

use self::model::{PAGE_GOAL, PAGE_SIZE, Paging, PlayState, Playback, Storage};
use super::{Job, Stock, spawn_call_in};
use crate::overlays::Dismiss;
use titanium::actions::{FocusHandle, InputEscape};

/// What the card tells the workbench around it.
pub enum SoundsEvent {
    Close,
}

pub struct SoundsView {
    stock: Entity<Stock>,
    focus: FocusHandle,
    query: Entity<TextInput>,
    zones: Vec<Option<String>>,
    langs: Vec<Option<String>>,
    zone_field: Entity<ChoiceField>,
    lang_field: Entity<ChoiceField>,
    storage: Storage,
    only_audio: bool,
    every: bool,
    items: Vec<StockSoundItem>,
    paging: Paging,
    /// The text the last query asked with: a Change event that leaves it as it is asks nothing.
    applied_query: String,
    loading: bool,
    note: String,
    generation: u64,
    scroll: UniformListScrollHandle,
    selected: Option<usize>,
    defs: Vec<StockSoundDef>,
    def_at: Option<usize>,
    reading_defs: bool,
    def_note: String,
    variant: usize,
    play: Playback,
    /// The selected definition's fields as read-only inputs, so their text can be selected and copied.
    field_inputs: Vec<(&'static str, Entity<TextInput>)>,
    handle: SoundHandle,
    preview: Arc<StockSoundPreview>,
    list_job: Option<Job>,
    detail_job: Option<Job>,
    export_job: Option<Job>,
    debounce: Option<Task<()>>,
    play_timer: Option<Task<()>>,
    _undecodable: Option<Task<()>>,
    copying: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SoundsEvent> for SoundsView {}

fn boxed_choice(
    label: &'static str,
    options: Vec<ChoiceOption>,
    selected: Option<usize>,
    window: &mut Window,
    cx: &mut Context<SoundsView>,
) -> Entity<ChoiceField> {
    cx.new(|cx| {
        let mut f = ChoiceField::new(label, options, selected, window, cx);
        f.set_boxed(true, cx);
        f
    })
}

impl SoundsView {
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    pub fn new(stock: Entity<Stock>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (library, output) = {
            let s = stock.read(cx);
            (s.library.clone(), s.output.clone())
        };
        let (zones, langs) = library.db().map(|db| db.sound_filters()).unwrap_or_default();
        let zone_list: Vec<Option<String>> = std::iter::once(None).chain(zones.into_iter().map(Some)).collect();
        let lang_list: Vec<Option<String>> = std::iter::once(None).chain(langs.into_iter().map(Some)).collect();
        let zone_options = zone_list.iter().map(|z| ChoiceOption::labelled(z.clone().unwrap_or_default(), z.clone().unwrap_or_else(|| "All zones".to_owned()))).collect();
        let lang_options = lang_list
            .iter()
            .map(|l| {
                let label = match l.as_deref() {
                    None => "Any language".to_owned(),
                    Some("all") => "Neutral (all)".to_owned(),
                    Some(other) => other.to_owned(),
                };
                ChoiceOption::labelled(l.clone().unwrap_or_default(), label)
            })
            .collect();
        let zone_field = boxed_choice("Zone", zone_options, Some(0), window, cx);
        let lang_field = boxed_choice("Language", lang_options, Some(0), window, cx);
        let query = cx.new(|cx| text_input("Search sound aliases: a name, or a pattern like wpn_*_fire", window, cx));
        let subs = vec![
            cx.subscribe_in(&query, window, |this: &mut Self, _, event: &TextInputEvent, window, cx| {
                if matches!(event, TextInputEvent::Change) {
                    let now = this.query.read(cx).value().to_string();
                    if model::query_changed(&this.applied_query, &now) {
                        this.run(true, window, cx);
                    }
                }
            }),
            cx.subscribe_in(&zone_field, window, |this: &mut Self, _, _: &ChoiceEvent, window, cx| this.run(false, window, cx)),
            cx.subscribe_in(&lang_field, window, |this: &mut Self, _, _: &ChoiceEvent, window, cx| this.run(false, window, cx)),
        ];
        let handle = output.handle();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        handle.on_undecodable(move |_| {
            tx.unbounded_send(()).ok();
        });
        let undecodable = cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                let alive = this.update(cx, |this, cx| {
                    this.play.undecodable();
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let folder = StockSoundPreview::session_folder(&std::env::temp_dir(), std::process::id());
        let preview = Arc::new(StockSoundPreview::new(Arc::new(library.clone()), folder));
        let mut view = SoundsView {
            stock,
            focus: cx.focus_handle(),
            query,
            zones: zone_list,
            langs: lang_list,
            zone_field,
            lang_field,
            storage: Storage::Any,
            only_audio: false,
            every: false,
            items: Vec::new(),
            paging: Paging::default(),
            applied_query: String::new(),
            loading: false,
            note: String::new(),
            generation: 0,
            scroll: UniformListScrollHandle::new(),
            selected: None,
            defs: Vec::new(),
            def_at: None,
            reading_defs: false,
            def_note: String::new(),
            variant: 0,
            play: Playback::default(),
            field_inputs: Vec::new(),
            handle,
            preview,
            list_job: None,
            detail_job: None,
            export_job: None,
            debounce: None,
            play_timer: None,
            _undecodable: Some(undecodable),
            copying: None,
            _subs: subs,
        };
        if library.can_ask() {
            view.run(false, window, cx);
        } else {
            view.note = model::NO_HELPER.to_owned();
        }
        view
    }

    fn zone(&self, cx: &App) -> Option<String> {
        self.zone_field.read(cx).selected().and_then(|i| self.zones.get(i).cloned().flatten())
    }

    fn lang(&self, cx: &App) -> Option<String> {
        self.lang_field.read(cx).selected().and_then(|i| self.langs.get(i).cloned().flatten())
    }

    fn has_filters(&self, cx: &App) -> bool {
        !self.query.read(cx).value().trim().is_empty()
            || self.zone(cx).is_some()
            || self.lang(cx).is_some()
            || self.storage != Storage::Any
            || self.only_audio
            || self.every
    }

    /// A new query: the list starts over (a newer query cancels and supersedes an older one). Typing waits
    /// [`model::SEARCH_DEBOUNCE_MS`]; every other filter asks at once.
    fn run(&mut self, delayed: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.generation += 1;
        self.list_job = None;
        self.loading = false;
        self.applied_query = self.query.read(cx).value().trim().to_owned();
        let generation = self.generation;
        self.debounce = Some(cx.spawn_in(window, async move |this, cx| {
            if delayed {
                cx.background_executor().timer(Duration::from_millis(model::SEARCH_DEBOUNCE_MS)).await;
            }
            this.update_in(cx, |this, window, cx| {
                if this.generation != generation {
                    return;
                }
                this.items.clear();
                this.paging.reset();
                this.note.clear();
                this.selected = None;
                this.clear_details();
                this.fill(PAGE_GOAL, window, cx);
            })
            .ok();
        }));
        window.refresh();
    }

    /// Adds about `goal` rows: the helper is asked for pages until that many pass the filters, or it runs out.
    fn fill(&mut self, goal: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || !self.paging.begin(goal) {
            return;
        }
        self.ask(window, cx);
    }

    /// One page from the helper.
    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        let generation = self.generation;
        let query = StockSoundQuery {
            query: self.query.read(cx).value().trim().to_owned(),
            zone: self.zone(cx),
            lang: self.lang(cx),
            status: self.only_audio.then(|| "ok".to_owned()),
            group: !self.every,
            limit: PAGE_SIZE,
            offset: self.paging.offset,
        };
        let library = self.stock.read(cx).library.clone();
        let storage = self.storage;
        self.list_job = Some(spawn_call_in(
            window,
            cx,
            move |cancel| library.sounds(&query, cancel),
            move |this: &mut Self, answer: Result<StockSoundPage, StockError>, window, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                match answer {
                    Ok(page) => {
                        let got = page.items.len();
                        let mut kept = 0;
                        for item in page.items {
                            if model::keeps(storage, &item) {
                                this.items.push(item);
                                kept += 1;
                            }
                        }
                        let again = this.paging.page(usize::try_from(page.total).unwrap_or(0), got, kept);
                        this.finish_count(cx);
                        if again {
                            this.ask(window, cx);
                        }
                    }
                    Err(StockError::Cancelled) => {}
                    Err(error) => {
                        this.paging.exhausted = true;
                        this.note = model::friendly(&error);
                    }
                }
                window.refresh();
            },
        ));
    }

    /// The empty note, once the list is finished and holds nothing.
    fn finish_count(&mut self, cx: &App) {
        if self.items.is_empty() && self.paging.exhausted {
            self.note = model::empty_note(self.has_filters(cx)).to_owned();
        }
    }

    fn count_text(&self) -> String {
        if !self.note.is_empty() && self.items.is_empty() {
            return String::new();
        }
        model::count_text(self.items.len(), self.paging.total, self.every, self.storage, self.paging.exhausted)
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.update(cx, |q, cx| q.set_value("", window, cx));
        self.zone_field.update(cx, |f, cx| f.set_selected(Some(0), cx));
        self.lang_field.update(cx, |f, cx| f.set_selected(Some(0), cx));
        self.storage = Storage::Any;
        self.only_audio = false;
        self.every = false;
        self.run(false, window, cx);
    }

    // ── The selected sound ───────────────────────────────────────────────────

    fn clear_details(&mut self) {
        self.stop_playback();
        self.detail_job = None;
        self.defs.clear();
        self.def_at = None;
        self.def_note.clear();
        self.reading_defs = false;
        self.variant = 0;
        self.field_inputs.clear();
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.items.get(index).cloned() else { return };
        self.selected = Some(index);
        self.clear_details();
        self.reading_defs = true;
        let library = self.stock.read(cx).library.clone();
        let every = self.every;
        let name = item.name.clone();
        self.detail_job = Some(spawn_call_in(
            window,
            cx,
            move |cancel| library.sound(&name, cancel),
            move |this: &mut Self, answer: Result<ap_stock::StockSoundDefs, StockError>, window, cx| {
                if this.selected != Some(index) {
                    return;
                }
                this.reading_defs = false;
                match answer {
                    Ok(defs) => {
                        let (mine, at) = model::definitions_for(&defs.definitions, &item, every);
                        if mine.is_empty() {
                            this.def_note = "The index holds no definition for this name.".to_owned();
                        }
                        this.defs = mine;
                        this.def_at = at;
                        this.refresh_fields(window, cx);
                    }
                    Err(StockError::Cancelled) => {}
                    Err(error) => this.def_note = model::friendly(&error),
                }
                window.refresh();
            },
        ));
        window.refresh();
    }

    fn pick_definition(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.def_at != Some(index) {
            self.def_at = Some(index);
            self.stop_playback();
            self.variant = 0;
            self.refresh_fields(window, cx);
            window.refresh();
        }
    }

    /// The pane's fields for the selected definition, each as a read-only input (its text can be selected and copied).
    fn refresh_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fields = self.def().map(model::fields_of).unwrap_or_default();
        self.field_inputs = fields
            .into_iter()
            .map(|(label, value)| {
                let input = cx.new(|cx| text_input("", window, cx));
                input.update(cx, |t, cx| t.set_value(value, window, cx));
                (label, input)
            })
            .collect();
    }

    fn def(&self) -> Option<&StockSoundDef> {
        self.def_at.and_then(|i| self.defs.get(i))
    }

    // ── Hearing it ───────────────────────────────────────────────────────────

    fn step(&mut self, forward: bool, window: &mut Window) {
        if let Some(d) = self.def() {
            self.variant = model::step_variant(self.variant, d.variants, forward);
            window.refresh();
        }
    }

    /// Silences the preview (the selection changed, or the card is closing).
    fn stop_playback(&mut self) {
        self.play_timer = None;
        self.export_job = None;
        self.handle.stop_all();
        self.play.reset();
    }

    fn toggle_play(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.play.state != PlayState::Idle {
            self.play_timer = None;
            self.export_job = None;
            self.handle.stop_all();
            self.play.stop();
            window.refresh();
            return;
        }
        let Some(def) = self.def().filter(|d| d.has_audio()).cloned() else { return };
        let variant = model::clamp_variant(self.variant, def.variants);
        let token = self.play.begin(variant);
        let preview = self.preview.clone();
        let (name, zone) = (def.name.clone(), def.zone.clone());
        self.export_job = Some(spawn_call_in(
            window,
            cx,
            move |cancel| preview.export(&name, Some(&zone), i32::try_from(variant).unwrap_or(0), cancel),
            move |this: &mut Self, answer: Result<std::path::PathBuf, StockError>, window, cx| {
                match answer {
                    Ok(path) => {
                        if !this.play.exported(token, &def) {
                            return;
                        }
                        this.handle.stop_all();
                        this.handle.play(&path, 1.0);
                        // It ends by itself after its length (at most 20 s) and 200 ms.
                        let wait = Duration::from_millis(model::play_wait_ms(def.duration_ms));
                        this.play_timer = Some(cx.spawn_in(window, async move |this, cx| {
                            cx.background_executor().timer(wait).await;
                            this.update_in(cx, |this, window, _| {
                                if this.play.ended(token) {
                                    window.refresh();
                                }
                            })
                            .ok();
                        }));
                    }
                    Err(StockError::Cancelled) => {}
                    Err(error) => this.play.failed(token, error.to_string()),
                }
                window.refresh();
            },
        ));
        window.refresh();
    }

    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(def) = self.def().filter(|d| model::can_copy(Some(d))).cloned() else { return };
        let variant = model::clamp_variant(self.variant, def.variants);
        self.copying = super::sound_copy::open(self.stock.clone(), def, variant, window, cx);
    }

    // ── Drawing ──────────────────────────────────────────────────────────────

    fn filters(&self, entity: &Entity<Self>, cx: &App) -> impl IntoElement + use<> {
        let storage = entity.clone();
        let audio = entity.clone();
        let each = entity.clone();
        let clear = entity.clone();
        let mut bar = hstack()
            .gap(Space::S2)
            .align(Align::Center)
            .child(vstack().grow().child(SearchField::new(&self.query)))
            .child(vstack().width(Width::FieldShort).child(self.zone_field.clone()))
            .child(vstack().width(Width::FieldShort).child(self.lang_field.clone()))
            .child(
                Segmented::new(
                    "sounds-storage",
                    "Storage",
                    Storage::ALL.iter().map(|s| SharedString::from(s.label())).collect(),
                    self.storage.index(),
                )
                .compact()
                .on_pick(move |i, window, cx| {
                    storage.update(cx, |s, cx| {
                        s.storage = Storage::ALL[i.min(2)];
                        s.run(false, window, cx);
                    });
                }),
            )
            .child(Checkbox::new("sounds-audio", "Has audio", self.only_audio).on_toggle(move |on, window, cx| {
                audio.update(cx, |s, cx| {
                    s.only_audio = on;
                    s.run(false, window, cx);
                });
            }))
            .child(Checkbox::new("sounds-each", "Each zone", self.every).on_toggle(move |on, window, cx| {
                each.update(cx, |s, cx| {
                    s.every = on;
                    s.run(false, window, cx);
                });
            }));
        if self.has_filters(cx) {
            bar = bar.child(
                Button::new("sounds-clear", "Clear filters")
                    .kind(ButtonKind::Link)
                    .size(ControlSize::Compact)
                    .on_click(move |_, window, cx| clear.update(cx, |s, cx| s.clear_filters(window, cx))),
            );
        }
        bar
    }

    fn list(&self, entity: &Entity<Self>) -> AnyElement {
        if self.items.is_empty() && !self.note.is_empty() {
            return vstack().grow().align(Align::Center).justify(Justify::Center).pad(Space::S6).child(text(Text::Body, self.note.clone()).fg(Fg::Muted)).into_any_element();
        }
        let items = self.items.clone();
        let selected = self.selected;
        let this = entity.clone();
        let header = hstack()
            .gap(Space::S2)
            .pad_x(Space::S4)
            .pad_y(Space::S1)
            .child(vstack().grow().child(text(Text::Caption, "Alias").fg(Fg::Subtle)))
            .child(vstack().width(Width::FieldShort).child(text(Text::Caption, "Zone").fg(Fg::Subtle)))
            .child(vstack().width(Width::Column72).child(text(Text::Caption, "Variants").fg(Fg::Subtle)))
            .child(vstack().width(Width::Column72).child(text(Text::Caption, "Storage").fg(Fg::Subtle)))
            .child(vstack().width(Width::Column72).child(text(Text::Caption, "Length").fg(Fg::Subtle)));
        let list = VirtualList::new("sounds-list", self.items.len(), &self.scroll, move |range, window, cx| {
            // The next page loads when the scroll comes within one viewport of the end.
            if model::near_end(range.end, range.len(), items.len()) {
                let more = this.clone();
                window.defer(cx, move |window, cx| more.update(cx, |s, cx| s.fill(PAGE_GOAL, window, cx)));
            }
            range
                .filter_map(|i| items.get(i).map(|item| (i, item)))
                .map(|(i, item)| {
                    let pick = this.clone();
                    let mut alias = item.name.clone();
                    let lang = model::lang_text(item);
                    if !lang.is_empty() {
                        alias.push_str(&format!("  ·  {lang}"));
                    }
                    if item.looping {
                        alias.push_str("  ·  loops");
                    }
                    let zone_tip = item.zones.join(", ");
                    let length = model::length_text(item);
                    ListRow::new(("sound", i), alias)
                        .mono()
                        .italic()
                        .selected(selected == Some(i))
                        .trailing(vstack().width(Width::FieldShort).child(text(Text::MonoSmall, model::zone_text(item)).fg(Fg::Muted).truncate().tooltip(zone_tip)))
                        .trailing(vstack().width(Width::Column72).child(text(Text::MonoSmall, model::variants_text(item)).fg(Fg::Muted)))
                        .trailing(vstack().width(Width::Column72).child(text(Text::MonoSmall, model::storage_text(item).to_owned()).fg(Fg::Muted)))
                        .trailing(vstack().width(Width::Column72).child(text(Text::MonoSmall, length).fg(if item.has_audio { Fg::Muted } else { Fg::Subtle })))
                        .on_click(move |window, cx| pick.update(cx, |s, cx| s.select(i, window, cx)))
                        .into_any_element()
                })
                .collect()
        })
        .label("Sound aliases")
        .row_height(RowHeight::Single);
        vstack().grow().child(header).child(divider()).child(list).into_any_element()
    }

    fn details(&self, entity: &Entity<Self>) -> AnyElement {
        let Some(item) = self.selected.and_then(|i| self.items.get(i)) else {
            return text(Text::Body, "Pick a sound to see its definition and hear it.").fg(Fg::Subtle).into_any_element();
        };
        let mut pane = vstack()
            .gap(Space::S3)
            .child(text(Text::Subhead, item.name.clone()).truncate().tooltip(item.name.clone()))
            .child(text(Text::Caption, "Read-only: defined by the game's sound banks.").fg(Fg::Subtle));
        if self.reading_defs {
            pane = pane.child(text(Text::Body, "Reading the definition…").fg(Fg::Muted));
        }
        if !self.def_note.is_empty() {
            pane = pane.child(text(Text::Body, self.def_note.clone()).fg(Fg::Muted));
        }
        if self.defs.len() > 1 {
            let mut defined = vstack().gap(Space::S0_5).child(text(Text::Caption, "Defined in").fg(Fg::Muted));
            for (i, d) in self.defs.iter().enumerate() {
                let pick = entity.clone();
                defined = defined.child(
                    ListRow::new(("sound-def", i), format!("{}  ·  {}", d.zone, d.bank))
                        .mono()
                        .compact()
                        .selected(self.def_at == Some(i))
                        .on_click(move |window, cx| pick.update(cx, |s, cx| s.pick_definition(i, window, cx))),
                );
            }
            pane = pane.child(defined);
        }
        if let Some(def) = self.def() {
            pane = pane.child(self.controls(def, entity));
            let mut fields = vstack().gap(Space::S1);
            for (label, input) in &self.field_inputs {
                fields = fields.child(
                    hstack()
                        .gap(Space::S2)
                        .align(Align::Center)
                        .child(vstack().width(Width::Column96).child(text(Text::Caption, *label).fg(Fg::Muted)))
                        .child(vstack().grow().child(TextField::new(input).mono().selectable())),
                );
            }
            pane = pane.child(divider()).child(fields);
        }
        pane.into_any_element()
    }

    fn controls(&self, def: &StockSoundDef, entity: &Entity<Self>) -> impl IntoElement + use<> {
        let play = entity.clone();
        let copy = entity.clone();
        let label = self.play.label();
        let mut play_button = Button::new("sound-play", label).kind(ButtonKind::Primary).size(ControlSize::Compact);
        play_button = if def.has_audio() {
            play_button.busy(self.play.state == PlayState::Reading).on_click(move |_, window, cx| play.update(cx, |s, cx| s.toggle_play(window, cx)))
        } else {
            play_button.disabled("This sound's audio was not found, so there is nothing to play.")
        };
        let tip = model::copy_tip(Some(def));
        let mut copy_button = Button::new("sound-copy", "Create local copy…").size(ControlSize::Compact);
        copy_button = if model::can_copy(Some(def)) {
            copy_button.tooltip(tip).on_click(move |_, window, cx| copy.update(cx, |s, cx| s.copy(window, cx)))
        } else {
            copy_button.disabled(tip)
        };
        let mut row = hstack().gap(Space::S2).align(Align::Center).child(play_button);
        if def.variants > 1 {
            let (prev, next) = (entity.clone(), entity.clone());
            row = row
                .child(
                    IconButton::new("sound-prev", Icon::StepBack, "Previous variant")
                        .on_click(move |_, window, cx| prev.update(cx, |s, _| s.step(false, window))),
                )
                .child(text(Text::Caption, model::variant_text(def, self.variant)).fg(Fg::Muted))
                .child(
                    IconButton::new("sound-next", Icon::StepForward, "Next variant")
                        .on_click(move |_, window, cx| next.update(cx, |s, _| s.step(true, window))),
                );
        }
        vstack()
            .gap(Space::S2)
            .child(row.child(spacer()).child(copy_button))
            .children((!self.play.text.is_empty()).then(|| text(Text::Caption, self.play.text.clone()).fg(Fg::Muted)))
            .children((!model::can_copy(Some(def))).then(|| text(Text::Caption, tip).fg(Fg::Subtle)))
    }
}

impl Drop for SoundsView {
    /// Closing the card silences the preview and deletes its temp folder (AP-SND-14).
    fn drop(&mut self) {
        self.handle.stop_all();
        self.preview.clear();
    }
}

impl Render for SoundsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let count = self.count_text();
        let status = hstack().gap(Space::S3).align(Align::Center).child(text(Text::Body, count).fg(Fg::Muted)).children(
            self.loading.then(|| vstack().width(Width::FieldShort).child(ProgressLine::new(None))),
        );
        let close = entity.clone();
        let header = hstack()
            .gap(Space::S2)
            .pad_x(Space::S4)
            .pad_y(Space::S3)
            .align(Align::Center)
            .child(text(Text::Subhead, "Stock sounds"))
            .child(text(Text::Body, "The game's sound aliases, from its sound banks").fg(Fg::Muted).truncate())
            .child(spacer())
            .child(
                Button::new("sounds-close", "Close")
                    .size(ControlSize::Compact)
                    .tooltip("Close Stock sounds (Esc)")
                    .on_click(move |_, _, cx| close.update(cx, |_, cx| cx.emit(SoundsEvent::Close))),
            );
        let (dismiss, escape) = (entity.clone(), entity.clone());
        key_scope("SoundsView", &self.focus)
            // Esc closes the card when it has the keyboard itself; inside a control that does not take it, the card does.
            .on_action(move |_: &Dismiss, window, cx| {
                if dismiss.read(cx).focus.is_focused(window) {
                    dismiss.update(cx, |_, cx| cx.emit(SoundsEvent::Close));
                } else {
                    cx.propagate();
                }
            })
            .on_action(move |_: &InputEscape, _, cx| escape.update(cx, |_, cx| cx.emit(SoundsEvent::Close)))
            .child(
                Card::new()
                    .grow()
                    .child(header)
                    .child(
                        vstack()
                            .grow()
                            .gap(Space::S3)
                            .pad_x(Space::S4)
                            .child(self.filters(&entity, cx))
                            .child(
                                hstack()
                                    .grow()
                                    .gap(Space::S4)
                                    .child(vstack().grow().child(self.list(&entity)))
                                    .child(vstack().width(Width::Picker430).scroll("sounds-details").child(self.details(&entity))),
                            ),
                    )
                    .child(divider())
                    .child(vstack().pad_x(Space::S4).pad_y(Space::S2).child(status)),
            )
    }
}

/// The stock entity when the Stock sounds card can open (available with an install or a stock backend). Without the
/// helper the helper panel opens instead; the first open with no index starts building one (AP-SND-14).
pub fn prepare(window: &mut Window, cx: &mut App) -> Option<Entity<Stock>> {
    let stock = Stock::get(cx)?;
    if !stock.read(cx).can_ask() {
        super::helper_panel::open(window, cx);
        return None;
    }
    if stock.read(cx).library.db().is_none() {
        stock.update(cx, |s, cx| s.build_index(cx));
    }
    Some(stock)
}
