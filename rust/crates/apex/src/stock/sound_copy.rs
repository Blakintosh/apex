//! Create local copy of a stock sound (AP-SND-24..28): which variants, which soundalias CSV the alias rows go into, then
//! the copy (the audio into `sound_assets\stock\<zone>`, one alias row per variant) and Undo. The writing is
//! `ap_stock::copy_sound`'s; this asks and shows (C# `StockSoundCopyViewModel`).

use std::path::PathBuf;
use std::sync::Arc;

use ap_stock::{
    CancelToken, SoundCopyError, SoundCsvChoice, StockSoundCopyPlan, StockSoundCopyResult, StockSoundDef, StockSoundUndoResult, copy_sound,
    csv_choices, preview_rows, sound_copy_problems, undo_sound_copy,
};
use futures::StreamExt as _;
use titanium::prelude::*;

use super::sounds::model::duration;
use super::{Job, Stock, spawn_call_in};

const MIX_NOTE_AFTER: &str = "Mix settings (volume, distance, pan, ducks) are not read from the game's banks: the rows use the soundalias defaults, with Bus bus_fx. Set them in the CSV.";
const MIX_NOTE: &str = "The audio is the bank's own stream, untouched. The alias's mix settings (volume, distance, pan, ducks) aren't read from the game's banks, so the rows leave them at the soundalias defaults and use Bus bus_fx.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Ready,
    Running,
    Done,
    Undone,
}

impl Stage {
    /// A backdrop click, Esc or Cancel closes the dialog when it is not running (AP-SND-26).
    fn allows_close(self) -> bool {
        self != Stage::Running
    }
}

/// The status line when there is no install to copy into (AP-SND-24): a line in the status bar, not a dialog.
pub const NO_INSTALL: &str = "There is no Black Ops III install to copy the sound into.";

/// "Created 3 local sounds" (AP-SND-26).
pub fn created_title(files: usize) -> String {
    format!("Created {files} local sound{}", if files == 1 { "" } else { "s" })
}

/// The files and rows the copy wrote, and "(a new file)" when it made the CSV.
pub fn created_detail(files: usize, rows: usize, folder: &str, alias: &str, csv_name: &str, csv_created: bool) -> String {
    format!(
        "{files} file{} in {}, and {rows} alias row{} for {alias} in {csv_name}{}",
        if files == 1 { "" } else { "s" },
        folder.trim_end_matches('\\'),
        if rows == 1 { "" } else { "s" },
        if csv_created { " (a new file)." } else { "." }
    )
}

/// The status bar's line once the copy is made.
pub fn copied_line(alias: &str, csv_name: &str) -> String {
    format!("Copied {alias} into {csv_name}")
}

/// "Undone: 3 files removed, the alias rows removed" (AP-SND-28).
pub fn undone_title(files_removed: usize, csv_deleted: bool, rows_removed: bool, csv_name: &str) -> String {
    format!(
        "Undone: {files_removed} file{} removed{}",
        if files_removed == 1 { "" } else { "s" },
        if csv_deleted {
            format!(", {csv_name} removed")
        } else if rows_removed {
            ", the alias rows removed".to_owned()
        } else {
            String::new()
        }
    )
}

/// What is left after an undo: the rows edited since stay and are named, or "Everything this copy wrote is gone."
pub fn undone_detail(kept: &[String]) -> String {
    if kept.is_empty() { "Everything this copy wrote is gone.".to_owned() } else { kept.join(" ") }
}

/// The line when Undo failed (Undo stays available).
pub fn undo_failed(message: &str) -> String {
    format!("Undo failed: {message}")
}

/// What checking a plan found, off the UI thread.
struct Checked {
    problem: String,
    files: String,
    rows: String,
}

/// The dialog's request to the window around it.
pub enum Event {
    /// The CSV the alias went into (kept in `ui.json`), and a line for the status bar.
    Copied { csv: PathBuf, line: String },
    Said(String),
}

pub struct SoundCopy {
    stock: Entity<Stock>,
    def: StockSoundDef,
    previewed: usize,
    sound_assets: PathBuf,
    choices: Vec<SoundCsvChoice>,
    csv_at: usize,
    csv_field: Entity<ChoiceField>,
    all_variants: bool,
    stage: Stage,
    problem: String,
    error: Option<SharedString>,
    files_text: String,
    rows_text: String,
    progress_text: String,
    progress: Option<f32>,
    result: Option<StockSoundCopyResult>,
    result_title: String,
    result_detail: String,
    after_text: String,
    can_undo: bool,
    check: Option<Job>,
    run: Option<Job>,
    browse: Option<Task<()>>,
    pump: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Event> for SoundCopy {}

impl SoundCopy {
    fn variants(&self) -> usize {
        usize::try_from(self.def.variants).unwrap_or(1).max(1)
    }

    fn audio_folder(&self) -> String {
        format!("sound_assets\\stock\\{}\\", ap_stock::safe_name(&self.def.zone))
    }

    fn plan(&self) -> StockSoundCopyPlan {
        StockSoundCopyPlan {
            alias: self.def.name.clone(),
            zone: self.def.zone.clone(),
            storage: ap_stock::storage_column(&self.def.storage).to_owned(),
            looping: self.def.looping,
            variants: if self.all_variants {
                (0..i32::try_from(self.variants()).unwrap_or(1)).collect()
            } else {
                vec![i32::try_from(self.previewed).unwrap_or(0)]
            },
            sound_assets_dir: self.sound_assets.clone(),
            csv_path: self.choices.get(self.csv_at).map(|c| c.path.clone()).unwrap_or_default(),
        }
    }

    fn create_label(&self) -> String {
        if self.variants() > 1 && self.all_variants {
            format!("Create {} local sounds", ap_model::query::group_thousands(self.variants()))
        } else {
            "Create local copy".to_owned()
        }
    }

    fn can_create(&self) -> bool {
        self.stage == Stage::Ready && self.problem.is_empty()
    }

    /// Looks at the plan: the problems that block it, the files and the rows it would write.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stage != Stage::Ready {
            return;
        }
        self.error = None;
        let plan = self.plan();
        self.check = Some(spawn_call_in(
            window,
            cx,
            move |_: &CancelToken| {
                let problems = sound_copy_problems(&plan);
                let files = match plan.variants.as_slice() {
                    [] => String::new(),
                    [one] => plan.file_name(*one),
                    [first, .., last] => format!("{} … {}  ({} files)", plan.file_name(*first), plan.file_name(*last), plan.variants.len()),
                };
                Checked { problem: problems.into_iter().next().unwrap_or_default(), files, rows: preview_rows(&plan).join("\n") }
            },
            |this: &mut Self, checked: Checked, window, _| {
                this.problem = checked.problem;
                this.files_text = checked.files;
                this.rows_text = checked.rows;
                window.refresh();
            },
        ));
        window.refresh();
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_create() {
            return;
        }
        let plan = self.plan();
        self.stage = Stage::Running;
        self.error = None;
        self.progress_text = "Starting…".to_owned();
        self.progress = Some(0.0);
        let library = self.stock.read(cx).library.clone();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<ap_stock::StockProgress>();
        let handler: ap_stock::ProgressHandler = Arc::new(move |p| {
            tx.unbounded_send(p).ok();
        });
        self.pump = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(p) = rx.next().await {
                let alive = this.update_in(cx, |this, window, _| {
                    this.progress_text =
                        if p.total > 0 { format!("{} ({} of {})", p.what, p.done, p.total) } else { p.what.clone() };
                    this.progress = (p.total > 0).then(|| p.done as f32 / p.total as f32);
                    window.refresh();
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
        self.run = Some(spawn_call_in(
            window,
            cx,
            move |cancel| -> Result<StockSoundCopyResult, String> {
                let guard = ap_files::WriteGuard::from_system();
                guard.check(&plan.sound_assets_dir).and_then(|()| guard.check(&plan.csv_path)).map_err(|e| e.to_string())?;
                copy_sound(&library, &plan, Some(&handler), cancel).map_err(|e| match e {
                    SoundCopyError::Refused(m) | SoundCopyError::Io(m) => m,
                    SoundCopyError::Stock(s) => s.to_string(),
                })
            },
            |this: &mut Self, answer: Result<StockSoundCopyResult, String>, window, cx| {
                match answer {
                    Ok(result) => {
                        let files = result.files.len();
                        let rows = result.rows.len();
                        let csv_name = result.csv_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        this.result_title = created_title(files);
                        this.result_detail = created_detail(files, rows, &this.audio_folder(), &this.def.name, &csv_name, result.csv_created);
                        this.after_text = MIX_NOTE_AFTER.to_owned();
                        this.can_undo = true;
                        this.stage = Stage::Done;
                        cx.emit(Event::Copied { csv: result.csv_path.clone(), line: copied_line(&this.def.name, &csv_name) });
                        this.result = Some(result);
                    }
                    Err(message) => {
                        this.stage = Stage::Ready;
                        this.error = Some(message.into());
                        this.refresh(window, cx);
                    }
                }
                window.refresh();
            },
        ));
        window.refresh();
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(result) = self.result.clone().filter(|_| self.can_undo) else { return };
        self.can_undo = false;
        self.run = Some(spawn_call_in(
            window,
            cx,
            move |_: &CancelToken| -> Result<StockSoundUndoResult, String> {
                ap_files::WriteGuard::from_system().check(&result.csv_path).map_err(|e| e.to_string())?;
                Ok(undo_sound_copy(&result))
            },
            |this: &mut Self, answer: Result<StockSoundUndoResult, String>, window, cx| {
                match answer {
                    Ok(undone) => {
                        let csv_name = this
                            .result
                            .as_ref()
                            .and_then(|r| r.csv_path.file_name().map(|n| n.to_string_lossy().into_owned()))
                            .unwrap_or_default();
                        this.result_title = undone_title(undone.files_removed, undone.csv_deleted, undone.rows_removed, &csv_name);
                        this.result_detail = undone_detail(&undone.kept);
                        this.after_text.clear();
                        this.stage = Stage::Undone;
                        cx.emit(Event::Said(format!("Undid the copy of {}", this.def.name)));
                    }
                    Err(message) => {
                        this.after_text = undo_failed(&message);
                        this.can_undo = true;
                    }
                }
                window.refresh();
            },
        ));
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pick = titanium::app::pick_file("Choose a soundalias CSV".into(), cx);
        self.browse = Some(cx.spawn_in(window, async move |this, cx| {
            let Some(path) = pick.await else { return };
            this.update_in(cx, |this, window, cx| {
                let at = this.choices.iter().position(|c| c.path.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy()));
                let at = at.unwrap_or_else(|| {
                    this.choices.insert(0, SoundCsvChoice::picked(path));
                    0
                });
                let options = this.choices.iter().map(|c| ChoiceOption::labelled(c.path.to_string_lossy().into_owned(), c.label.clone())).collect();
                this.csv_at = at;
                this.csv_field.update(cx, |f, cx| f.set_options(options, Some(at), cx));
                this.refresh(window, cx);
            })
            .ok();
        }));
    }

    fn plan_body(&self, entity: &Entity<Self>) -> AnyElement {
        let browse = entity.clone();
        let mut body = vstack().gap(Space::S3).child(Field::new(
            "Add the alias to",
            hstack()
                .gap(Space::S2)
                .align(Align::Center)
                .child(vstack().grow().child(self.csv_field.clone()))
                .child(
                    Button::new("sound-copy-browse", "Browse…")
                        .size(ControlSize::Compact)
                        .on_click(move |_, window, cx| browse.update(cx, |s, cx| s.browse(window, cx))),
                ),
        ));
        if self.variants() > 1 {
            let pick = entity.clone();
            body = body.child(Field::new(
                "Variants",
                Segmented::new(
                    "sound-copy-variants",
                    "Variants",
                    vec![
                        format!("All {} variants", ap_model::query::group_thousands(self.variants())).into(),
                        format!("Only variant {}, the one selected", self.previewed + 1).into(),
                    ],
                    usize::from(!self.all_variants),
                )
                .on_pick(move |i, window, cx| {
                    pick.update(cx, |s, cx| {
                        s.all_variants = i == 0;
                        s.refresh(window, cx);
                    });
                }),
            ));
        }
        body.child(Field::new(
            "The audio goes to",
            panel(Surface::Sunken).border(Border::Default).radius(Radius::Sm).pad(Space::S2).child(
                text(Text::MonoSmall, format!("{}{}", self.audio_folder(), self.files_text)).fg(Fg::Muted).truncate(),
            ),
        ))
        .child(Field::new(
            "The rows it adds",
            panel(Surface::Sunken).border(Border::Default).radius(Radius::Sm).pad(Space::S2).child(
                vstack()
                    .max_height(ListHeight::Short)
                    .scroll("sound-copy-rows")
                    .children(self.rows_text.lines().map(|line| text(Text::MonoSmall, line.to_owned()).truncate())),
            ),
        ))
        .child(text(Text::Caption, MIX_NOTE).fg(Fg::Subtle))
        .into_any_element()
    }

    fn result_body(&self) -> AnyElement {
        vstack()
            .gap(Space::S3)
            .child(text(Text::Subhead, self.result_title.clone()))
            .child(text(Text::Body, self.result_detail.clone()).fg(Fg::Muted))
            .child(text(Text::Caption, self.after_text.clone()).fg(Fg::Subtle))
            .into_any_element()
    }
}

/// Opens the copy dialog for `def` (variant `previewed` is the one selected in the window), over `window`. The
/// install's folders are looked at off the UI thread first.
pub fn open(stock: Entity<Stock>, def: StockSoundDef, previewed: usize, window: &mut Window, cx: &mut App) -> Option<Task<()>> {
    if titanium::overlay::is_dialog_open(window, cx) {
        return None;
    }
    let Some(bo3) = stock.read(cx).bo3.clone() else {
        cx.emit_event_note(NO_INSTALL);
        return None;
    };
    let sound_assets = bo3.join("sound_assets");
    let aliases = bo3.join("share").join("raw").join("sound").join("aliases");
    let last = crate::persist::settings::snapshot(cx).sound_alias_file.clone().map(PathBuf::from);
    let scan = crate::guard::GuardedSpawn::guarded_spawn(&*cx, move || csv_choices(&aliases, last.as_deref()).into_iter().map(|c| (c, last.clone())).collect::<Vec<_>>());
    Some(window.spawn(cx, async move |cx| {
        let Some(found) = scan.await else { return };
        cx.update(|window, cx| show(stock, def, previewed, sound_assets, found, window, cx)).ok();
    }))
}

fn boxed_choice(
    label: &'static str,
    options: Vec<ChoiceOption>,
    selected: Option<usize>,
    window: &mut Window,
    cx: &mut Context<SoundCopy>,
) -> Entity<ChoiceField> {
    cx.new(|cx| {
        let mut f = ChoiceField::new(label, options, selected, window, cx);
        f.set_boxed(true, cx);
        f
    })
}

fn show(
    stock: Entity<Stock>,
    def: StockSoundDef,
    previewed: usize,
    sound_assets: PathBuf,
    found: Vec<(SoundCsvChoice, Option<PathBuf>)>,
    window: &mut Window,
    cx: &mut App,
) {
    if titanium::overlay::is_dialog_open(window, cx) {
        return;
    }
    let last = found.first().and_then(|f| f.1.clone());
    let choices: Vec<SoundCsvChoice> = found.into_iter().map(|f| f.0).collect();
    let alias = def.name.clone();
    let subtitle = format!("{}  ·  {}{}  ·  {}", def.zone, def.storage, if def.looping { "  ·  looping" } else { "" }, duration(def.duration_ms));
    let dialog = cx.new(|cx| {
        let csv_at = last
            .and_then(|l| choices.iter().position(|c| c.path.to_string_lossy().eq_ignore_ascii_case(&l.to_string_lossy())))
            .unwrap_or(0);
        let options = choices.iter().map(|c| ChoiceOption::labelled(c.path.to_string_lossy().into_owned(), c.label.clone())).collect();
        let csv_field = boxed_choice("Soundalias CSV", options, Some(csv_at), window, cx);
        let sub = cx.subscribe_in(&csv_field, window, |this: &mut SoundCopy, _, ChoiceEvent::Pick(i), window, cx| {
            this.csv_at = *i;
            this.refresh(window, cx);
        });
        let mut d = SoundCopy {
            stock,
            previewed: previewed.min(usize::try_from(def.variants.max(1)).unwrap_or(1) - 1),
            def,
            sound_assets,
            choices,
            csv_at,
            csv_field,
            all_variants: true,
            stage: Stage::Ready,
            problem: String::new(),
            error: None,
            files_text: String::new(),
            rows_text: String::new(),
            progress_text: String::new(),
            progress: None,
            result: None,
            result_title: String::new(),
            result_detail: String::new(),
            after_text: String::new(),
            can_undo: false,
            check: None,
            run: None,
            browse: None,
            pump: None,
            _subs: vec![sub],
        };
        d.refresh(window, cx);
        d
    });
    // What the dialog tells the app: the CSV it used is remembered at once, and a line goes to the status bar.
    let relay = cx.subscribe(&dialog, |_, event: &Event, cx| match event {
        Event::Copied { csv, line } => {
            let csv = csv.to_string_lossy().into_owned();
            if let Some(settings) = crate::persist::settings::get(cx) {
                settings.update(cx, |s, _| s.save_now(move |u| u.sound_alias_file = Some(csv)));
            }
            cx.emit_event_note(line);
        }
        Event::Said(line) => cx.emit_event_note(line),
    });
    let state = dialog.clone();
    titanium::overlay::open_dialog(window, cx, move |_, cx| {
        let _keep = &relay;
        let s = state.read(cx);
        let shown_result = matches!(s.stage, Stage::Done | Stage::Undone);
        let body = if shown_result { s.result_body() } else { s.plan_body(&state) };
        let go = state.clone();
        let mut spec = if shown_result {
            DialogSpec::message("Create local copy", body, "Done")
        } else {
            DialogSpec::new("Create local copy", body, Verb::new(s.create_label()), move |window, cx| {
                go.update(cx, |s, cx| s.create(window, cx));
                window.refresh();
            })
            .blocked((!s.can_create()).then(|| {
                SharedString::from(if s.stage == Stage::Running { "The copy is being made.".to_owned() } else { s.problem.clone() })
            }))
            .busy(s.stage == Stage::Running)
        }
        .subtitle(format!("{alias}  ·  sound  ·  {subtitle}"))
        .width(Width::Dialog560)
        .guard_close({
            let state = state.clone();
            move |_, cx| state.read(cx).stage.allows_close()
        })
        .lock_cancel((s.stage == Stage::Running).then(|| SharedString::from("The copy is being made.")));
        if s.stage == Stage::Running {
            spec = spec.status(
                vstack()
                    .gap(Space::S1)
                    .child(ProgressLine::new(s.progress))
                    .child(text(Text::Caption, s.progress_text.clone()).fg(Fg::Muted).truncate()),
            );
        } else if !s.problem.is_empty() && !shown_result {
            spec = spec.status(text(Text::Caption, s.problem.clone()).intent(Intent::Danger));
        }
        spec = spec.error(s.error.clone());
        if shown_result && s.can_undo {
            let undo = state.clone();
            spec = spec.secondary("Undo", move |window, cx| undo.update(cx, |s, cx| s.undo(window, cx)));
        }
        spec
    });
}

/// A line for the status bar, from wherever the dialog was opened: the global stock entity forwards it to the workbench.
trait NoteExt {
    fn emit_event_note(&mut self, line: &str);
}

impl NoteExt for App {
    fn emit_event_note(&mut self, line: &str) {
        if let Some(stock) = Stock::get(self) {
            let line = line.to_owned();
            stock.update(self, |_, cx| cx.emit(super::Note(line)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_snd_24_no_install_is_a_status_line_not_a_dialog() {
        assert_eq!(NO_INSTALL, "There is no Black Ops III install to copy the sound into.");
    }

    #[test]
    fn ap_snd_26_the_success_text_names_the_files_the_rows_and_a_new_csv() {
        assert_eq!(created_title(1), "Created 1 local sound");
        assert_eq!(created_title(8), "Created 8 local sounds");
        assert_eq!(
            created_detail(8, 8, "sound_assets\\stock\\zm_a\\", "wpn_fire", "stock_sounds.csv", true),
            "8 files in sound_assets\\stock\\zm_a, and 8 alias rows for wpn_fire in stock_sounds.csv (a new file)."
        );
        assert_eq!(
            created_detail(1, 1, "sound_assets\\stock\\zm_a\\", "wpn_fire", "mine.csv", false),
            "1 file in sound_assets\\stock\\zm_a, and 1 alias row for wpn_fire in mine.csv."
        );
        assert_eq!(copied_line("wpn_fire", "mine.csv"), "Copied wpn_fire into mine.csv");
    }

    #[test]
    fn ap_snd_26_cancel_and_close_wait_while_it_runs() {
        assert!(!Stage::Running.allows_close());
        for stage in [Stage::Ready, Stage::Done, Stage::Undone] {
            assert!(stage.allows_close(), "{stage:?}");
        }
    }

    #[test]
    fn ap_snd_28_the_undo_wording() {
        assert_eq!(undone_title(3, false, true, "mine.csv"), "Undone: 3 files removed, the alias rows removed");
        assert_eq!(undone_title(1, true, false, "stock_sounds.csv"), "Undone: 1 file removed, stock_sounds.csv removed");
        assert_eq!(undone_title(0, false, false, "x.csv"), "Undone: 0 files removed");
        assert_eq!(undone_detail(&[]), "Everything this copy wrote is gone.");
        assert_eq!(undone_detail(&["Row 3 was edited and stays.".into(), "Row 5 too.".into()]), "Row 3 was edited and stays. Row 5 too.");
        assert_eq!(undo_failed("locked"), "Undo failed: locked");
    }
}
