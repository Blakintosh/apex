//! Deffile buttons (AP-EDT-14, AP-UNDO-20, AP-PROP-74): the button groups an asset's deffile lays out (APE's
//! `AddEntry_ButtonGroup`), sitting above the property registered after them or at their section's end. A click runs
//! the button's callback against the asset's current values off the UI thread; what it writes lands as one undo step,
//! through the same path as any edit. A question the script asks waits on the UI thread's dialog.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;

use ap_gdf::buttons::{ButtonRequest, ButtonServices, DeffileButtonGroup, DeffileButtonRun};
use ap_gdf::{AssetSchema, CiMap, PropertyKind};
use ap_model::record::{RecordId, values_equal};
use futures::StreamExt as _;
use titanium::prelude::*;

use super::{AssetEditor, EditorEvent, clock};
use crate::guard::GuardedSpawn as _;

/// The most questions or messages one click may put up (a script stuck asking would otherwise never end).
pub const MAX_MESSAGES: usize = 20;
/// How long a callback may run in milliseconds, not counting time a question waits on the user.
const TIME_LIMIT_MS: u64 = 5_000;

/// A button group placed in the form: its section and the property it sits above (the section's end when `None`).
#[derive(Clone, Debug)]
pub struct GroupRow {
    pub group: DeffileButtonGroup,
    pub section: usize,
    pub anchor: Option<usize>,
}

/// The xanim deffile's Populate button, which Apex does not show: the Preview settings' default viewhands cover what it
/// was for (docs/rust/parity.md, Decisions).
fn dropped(anim: bool, button: &ap_gdf::buttons::DeffileButton) -> bool {
    anim && button.label.eq_ignore_ascii_case("Populate")
}

/// The groups the deffile shows for the asset (an xanim's, without Populate), placed in `form`.
pub fn place(form: &super::form::Form, groups: &[DeffileButtonGroup], anim: bool) -> Vec<GroupRow> {
    let groups: Vec<DeffileButtonGroup> = groups
        .iter()
        .map(|g| DeffileButtonGroup { buttons: g.buttons.iter().filter(|b| !dropped(anim, b)).cloned().collect(), ..g.clone() })
        .collect();
    groups
        .iter()
        .filter(|g| g.visible && !g.buttons.is_empty())
        .filter_map(|group| {
            // A section titled by a value keeps the name it opened with: the group goes where the property it sits above is.
            let anchor = group.anchor_key.as_deref().and_then(|k| form.find(k));
            let section = form
                .sections
                .iter()
                .position(|s| s.name == group.category)
                .or_else(|| anchor.map(|a| form.props[a].section))?;
            let anchor = anchor.filter(|&a| form.props[a].section == section);
            Some(GroupRow { group: group.clone(), section, anchor })
        })
        .collect()
}

/// "Medal 4 → Add Item": the group, then the button. The title is the category when the deffile left it empty or gave it
/// a generic word, and loses its dangling dash and colon (AP-PROP-74).
pub fn button_title(group: &DeffileButtonGroup, label: &str) -> String {
    let base = if matches!(group.title.as_str(), "" | "Edit" | "Copy" | "Validation") { &group.category } else { &group.title };
    format!("{} → {label}", base.trim_end_matches([' ', '-', ':']))
}

/// A question the script asked, to be put to the user.
struct Ask {
    text: String,
    reply: mpsc::Sender<Answer>,
}

enum Answer {
    Yes,
    No,
    /// A dialog was already open: the question isn't put.
    Busy,
}

/// The app's side of a running callback, on the script's thread.
struct Services {
    asks: futures::channel::mpsc::UnboundedSender<Ask>,
    install: Option<PathBuf>,
    notices: RefCell<Vec<String>>,
    messages: Cell<usize>,
    /// Milliseconds spent waiting on the user.
    waited: Cell<u64>,
    show_model_info: Cell<bool>,
    refused: RefCell<Option<String>>,
}

impl ButtonServices for Services {
    fn message_box(&self, text: &str, buttons: &str) -> Result<String, String> {
        self.messages.set(self.messages.get() + 1);
        if self.messages.get() > MAX_MESSAGES {
            return Err(format!("the script put up more than {MAX_MESSAGES} messages"));
        }
        if !buttons.eq_ignore_ascii_case("YESNO") {
            self.notices.borrow_mut().push(text.to_owned());
            return Ok("OK".to_owned());
        }
        // "Are you sure you want to remove Medal 3?": what follows is one undo step, so Apex doesn't ask.
        if text.to_lowercase().starts_with("are you sure") {
            return Ok("YES".to_owned());
        }
        let (reply, answer) = mpsc::channel();
        if self.asks.unbounded_send(Ask { text: text.to_owned(), reply }).is_err() {
            return Ok("NO".to_owned());
        }
        let waiting = clock::now();
        let answer = answer.recv();
        self.waited.set(self.waited.get() + clock::now().since(waiting));
        match answer {
            Ok(Answer::Yes) => Ok("YES".to_owned()),
            Ok(Answer::No) | Err(_) => Ok("NO".to_owned()),
            Ok(Answer::Busy) => {
                let why = "another question was open when the deffile asked, so it wasn't put.".to_owned();
                *self.refused.borrow_mut() = Some(why.clone());
                Err(why)
            }
        }
    }

    fn show_xmodel_info(&self, _: &str) {
        self.show_model_info.set(true);
    }

    fn read_text_file(&self, path: &str) -> Vec<String> {
        self.install.as_deref().map(|root| ap_files::field_files::read_install_text(root, path)).unwrap_or_default()
    }

    fn clipboard_get(&self, key: &str) -> String {
        ap_files::field_files::deffile_clipboard_get(key)
    }

    fn clipboard_set(&self, key: &str, value: &str) {
        ap_files::field_files::deffile_clipboard_set(key, value);
    }
}

/// What a finished click brings back to the UI thread.
struct Finished {
    run: Option<DeffileButtonRun>,
    notices: Vec<String>,
    show_model_info: bool,
    refused: Option<String>,
}

/// The values a click read, kept for applying what it wrote.
struct Inputs {
    effective: CiMap<String>,
    parents: Option<CiMap<String>>,
    unsaved: CiMap<String>,
    schema: Option<Arc<AssetSchema>>,
}

impl Inputs {
    fn default_of(&self, key: &str) -> String {
        self.schema
            .as_ref()
            .and_then(|s| s.find(key).map(|d| d.default.clone()))
            .or_else(|| self.unsaved.get(key).cloned())
            .unwrap_or_default()
    }

    fn value_of(&self, key: &str) -> String {
        self.effective.get(key).cloned().unwrap_or_else(|| self.default_of(key))
    }

    fn inherited_of(&self, key: &str) -> String {
        self.parents.as_ref().and_then(|p| p.get(key).cloned()).unwrap_or_else(|| self.default_of(key))
    }
}

fn ci_map(values: &ap_model::record::Values) -> CiMap<String> {
    let mut out = CiMap::new();
    for (k, v) in values.iter() {
        out.insert(k, v.clone());
    }
    out
}

/// The asset's values and each ancestor's, as they are now: a click applies only if none moved while it ran.
type Snapshot = Vec<(RecordId, Vec<(String, String)>)>;

fn snapshot(store: &ap_model::store::AssetStore, id: RecordId) -> Snapshot {
    std::iter::once(id)
        .chain(store.ancestors(id))
        .map(|r| (r, store.values(r).iter().map(|(k, v)| (k.to_owned(), v.clone())).collect()))
        .collect()
}

/// The first record whose values differ from `before`, and a key that did.
fn moved(store: &ap_model::store::AssetStore, before: &Snapshot) -> Option<(RecordId, String)> {
    for (id, values) in before {
        let now = store.values(*id);
        for (k, v) in values {
            if now.get(k) != Some(v) {
                return Some((*id, k.clone()));
            }
        }
        if let Some((k, _)) = now.iter().find(|(k, _)| !values.iter().any(|(b, _)| b.eq_ignore_ascii_case(k))) {
            return Some((*id, k.to_owned()));
        }
    }
    None
}

fn truthy(value: &str) -> bool {
    !(value.is_empty() || value == "0" || value.eq_ignore_ascii_case("false"))
}

/// What a click wrote, as the edits that make it: a key and its new value (`None`: the asset stops specifying it). A
/// number or switch entry holds a number or a switch whatever text it's given.
fn candidates(run: &DeffileButtonRun, inputs: &Inputs, own: &dyn Fn(&str) -> bool) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let cleared_alone = run.cleared.iter().map(|(k, _)| k).filter(|k| !run.written.contains(k));
    let keys: Vec<String> = run.written.keys().map(str::to_owned).chain(cleared_alone.map(str::to_owned)).collect();
    for key in keys {
        let def = inputs.schema.as_ref().and_then(|s| s.find(&key));
        let mut target = run.written.get(&key).map(|value| match def.map(|d| d.kind) {
            Some(PropertyKind::Number) if ap_model::validate::parse_number(value).is_none() => "0".to_owned(),
            Some(PropertyKind::Toggle) if value != "0" && value != "1" => if truthy(value) { "1" } else { "0" }.to_owned(),
            _ => value.clone(),
        });
        // ClearSpecified then set to what it inherits anyway: it stays un-specified.
        if target.as_deref().is_some_and(|t| run.cleared.contains(&key) && values_equal(&inputs.inherited_of(&key), t)) {
            target = None;
        }
        // ClearSpecified alone: the asset stops specifying the key, and inherits it.
        let unchanged = match &target {
            None => !own(&key),
            Some(t) => values_equal(&inputs.value_of(&key), t),
        };
        if !unchanged {
            out.push((key, target));
        }
    }
    out
}

impl AssetEditor {
    /// Runs button `k` of group `g`.
    pub(super) fn run_button(&mut self, g: usize, k: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.groups.get(g) else { return };
        let Some(button) = row.group.buttons.get(k).cloned() else { return };
        let what = button_title(&row.group, &button.label);
        if let Some(running) = &self.button_running {
            let text = format!("{running} is still running. Click {} again when it's done.", button.label);
            cx.emit(EditorEvent::Status(text.into()));
            return;
        }
        let doc = self.document.read(cx);
        let store = &doc.store;
        let (id, now_store) = (self.id, snapshot(store, self.id));
        let inputs = Inputs {
            effective: ci_map(&store.effective_values(id)),
            parents: store.parent_chain_values(id).map(|p| ci_map(&p)),
            unsaved: self.overlay.as_ref().map(|o| o.unsaved_values.clone()).unwrap_or_default(),
            schema: self.schema.clone(),
        };
        let rec = store.record(id);
        let (type_name, asset_name) = (rec.type_name().to_owned(), rec.name().to_owned());
        let runtime = doc.runtime.clone();
        let install = doc.root.clone();
        self.button_running = Some(what.clone());
        let (asks, mut questions) = futures::channel::mpsc::unbounded::<Ask>();
        let thread_inputs = Inputs {
            effective: inputs.effective.clone(),
            parents: inputs.parents.clone(),
            unsaved: inputs.unsaved.clone(),
            schema: inputs.schema.clone(),
        };
        let job = button.clone();
        let run = cx.guarded_spawn(move || {
            let started = clock::now();
            let services = Rc::new(Services {
                asks,
                install,
                notices: RefCell::new(Vec::new()),
                messages: Cell::new(0),
                waited: Cell::new(0),
                show_model_info: Cell::new(false),
                refused: RefCell::new(None),
            });
            let values = Arc::new(thread_inputs.effective.clone());
            let shared = Rc::new(thread_inputs);
            let (for_value, for_inherited) = (shared.clone(), shared);
            let waited = services.clone();
            let overdue = move || clock::now().since(started).saturating_sub(waited.waited.get()) > TIME_LIMIT_MS;
            let run = runtime.run_button(
                &type_name,
                ButtonRequest {
                    asset_name: &asset_name,
                    values,
                    value_of: Rc::new(move |k| for_value.value_of(k)),
                    inherited_of: Rc::new(move |k| for_inherited.inherited_of(k)),
                    button: &job,
                    services: services.clone(),
                    techsets: runtime.techsets().cloned(),
                    overdue: Some(&overdue),
                },
            );
            Finished {
                run,
                notices: services.notices.borrow().clone(),
                show_model_info: services.show_model_info.get(),
                refused: services.refused.borrow().clone(),
            }
        });
        // The questions it asks are put here, one at a time, while the script waits.
        cx.spawn_in(window, async move |this, cx| {
            while let Some(ask) = questions.next().await {
                if this.update_in(cx, |e, window, cx| e.put_question(ask, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let Some(finished) = run.await else { return };
            this.update_in(cx, |e, window, cx| e.button_done(what, finished, inputs, now_store, window, cx)).ok();
        })
        .detach();
    }

    /// A question the script asked: a dialog with the script's words; Cancel or Esc is No. Never over another dialog.
    fn put_question(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
        if titanium::overlay::is_dialog_open(window, cx) {
            ask.reply.send(Answer::Busy).ok();
            return;
        }
        let answered = Rc::new(Cell::new(false));
        let reply = ask.reply;
        let (yes, no) = (reply.clone(), reply);
        let (on_yes, on_no) = (answered.clone(), answered);
        let text = SharedString::from(ask.text);
        titanium::overlay::open_dialog(window, cx, move |_, _| {
            let (yes, no) = (yes.clone(), no.clone());
            let (on_yes, on_no) = (on_yes.clone(), on_no.clone());
            DialogSpec::new(
                "The deffile asks",
                text_body(text.clone()),
                Verb::new("Continue"),
                move |window, cx| {
                    on_yes.set(true);
                    yes.send(Answer::Yes).ok();
                    titanium::overlay::close_dialog(window, cx);
                },
            )
            .subtitle("Ctrl+Z undoes whatever it changes.")
            .cancel("Stop")
            .on_close(move |_, _| {
                if !on_no.replace(true) {
                    no.send(Answer::No).ok();
                }
            })
        });
    }

    /// Only values the asset keeps: a group's own value (numLods) or a SetSave(false) entry stays in the run. An entry the
    /// schema lacks is kept when the asset's run after the click saves it (a scriptbundle's new second object). Says
    /// so when the deffile can't be re-run to tell.
    fn keep_saved(
        &self,
        writes: &mut Vec<(String, Option<String>)>,
        inputs: &Inputs,
        own_has: &dyn Fn(&str) -> bool,
        cx: &App,
    ) -> Option<String> {
        let off_schema: Vec<String> = writes
            .iter()
            .filter(|(k, t)| t.is_some() && inputs.schema.as_ref().is_none_or(|s| s.find(k).is_none()) && !own_has(k))
            .map(|(k, _)| k.clone())
            .collect();
        if off_schema.is_empty() {
            return None;
        }
        let mut after = inputs.effective.clone();
        for (k, t) in writes.iter() {
            match t {
                Some(t) => after.insert(k, t.clone()),
                None => {
                    after.remove(k);
                }
            }
        }
        let doc = self.document.read(cx);
        let rec = doc.store.record(self.id);
        let saved = inputs.schema.as_ref().and_then(|schema| {
            doc.runtime
                .evaluate_overlay(rec.type_name(), rec.name(), &Arc::new(after), schema, false)
                .map(|o| o.saved_off_schema.clone())
        });
        if let Some(saved) = saved {
            writes.retain(|(k, _)| !off_schema.contains(k) || saved.contains(k));
            return None;
        }
        // The deffile's run failed after the click, so which of them it saves is unknown: keep what its run before
        // the click had as entries, and say so.
        let registered = |k: &str| self.overlay.as_ref().is_some_and(|o| o.rules.contains(k));
        writes.retain(|(k, _)| !off_schema.contains(k) || registered(k));
        let kept = off_schema.iter().filter(|k| writes.iter().any(|(w, _)| w == *k)).count();
        Some(format!(
            "Apex couldn't re-run the deffile to check which of its new values it saves, so {}",
            match kept {
                0 => "it kept none of them.".to_owned(),
                1 => "it kept the one it has an entry for.".to_owned(),
                n => format!("it kept the {n} it has entries for."),
            }
        ))
    }

    /// The script finished: what it wrote lands as one undo step (AP-UNDO-20), unless the values moved while it
    /// waited on a question.
    fn button_done(
        &mut self,
        what: String,
        finished: Finished,
        inputs: Inputs,
        before: Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.button_running = None;
        let Some(run) = finished.run else { return };
        let say = |cx: &mut Context<Self>, text: String| cx.emit(EditorEvent::Status(text.into()));
        if let Some(refused) = &finished.refused {
            say(cx, format!("{what}: {refused} Nothing changed; click it again."));
            return;
        }
        // Any change to this asset or an ancestor counts: the deffile ran ahead of the callback and its globals came
        // from values the callback never reads itself.
        let still_there = self.document.read(cx).store.record(self.id).is_live();
        if !still_there {
            return;
        }
        if let Some((record, key)) = moved(&self.document.read(cx).store, &before) {
            let label = if record == self.id {
                self.form.find(&key).map_or(key, |p| self.form.props[p].def.label.clone())
            } else {
                self.document.read(cx).store.record(record).name().to_owned()
            };
            say(cx, format!("{what}: {label} changed while the deffile was waiting, so nothing was applied. Click it again."));
            return;
        }
        let own_has = |key: &str| self.document.read(cx).store.values(self.id).contains_key(key);
        let mut writes = candidates(&run, &inputs, &own_has);
        let fallback = self.keep_saved(&mut writes, &inputs, &own_has, cx);
        let (id, now) = (self.id, clock::now());
        let changes = if writes.is_empty() {
            Vec::new()
        } else {
            self.document.update(cx, |d, _| d.store.apply_step(id, &writes, None, now))
        };
        if !changes.is_empty() {
            self.refresh(window, cx);
            self.document.update(cx, |_, cx| cx.notify());
            cx.emit(EditorEvent::Edited);
        }
        let n = changes.len();
        let status = if n == 0 {
            format!("{what}: nothing to change")
        } else {
            format!("{what}: {n} value{} changed. Ctrl+Z undoes it.", if n == 1 { "" } else { "s" })
        };
        say(cx, status);
        // Everything the run has to say, in one message: why it stopped first, then the deffile's own words.
        let mut said: Vec<String> = Vec::new();
        if run.error.is_some() {
            said.push(if n == 0 {
                format!("{what} stopped: the deffile's script failed.")
            } else {
                format!("{what} stopped partway: the deffile's script failed. What it did before that is applied.")
            });
        }
        if finished.show_model_info {
            said.push(format!("{}: model info shows in the preview once the model has loaded.", self.header.name));
        }
        said.extend(finished.notices);
        said.extend(fallback);
        if !said.is_empty() {
            let mut body = said.join(" ");
            if let Some(error) = &run.error {
                body.push_str(&format!("\n\n{error}"));
            }
            titanium::overlay::message(window, cx, what, body);
        }
        if let Some(scroll_to) = run.scroll_to {
            self.go_to_property(&scroll_to, window, cx);
        }
    }
}

/// The question's words as a dialog body.
fn text_body(words: SharedString) -> impl IntoElement {
    text(Text::Body, words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(title: &str, category: &str) -> DeffileButtonGroup {
        DeffileButtonGroup {
            name: "g".into(),
            title: title.into(),
            tool_tip: None,
            category: category.into(),
            anchor_key: None,
            next_key: None,
            visible: true,
            enabled: true,
            buttons: Vec::new(),
        }
    }

    #[test]
    fn ap_prop_74_a_button_is_named_group_arrow_button() {
        assert_eq!(button_title(&group("Medal 4 -", "Medals"), "Add Item"), "Medal 4 → Add Item");
        // A generic word or nothing: the category stands in.
        assert_eq!(button_title(&group("Edit", "Notetracks"), "Copy"), "Notetracks → Copy");
        assert_eq!(button_title(&group("", "LODs:"), "3"), "LODs → 3");
    }

    #[test]
    fn an_xanims_populate_button_is_not_shown_and_other_buttons_are() {
        let button = |label: &str| ap_gdf::buttons::DeffileButton { label: label.into(), callback: String::new(), param: String::new() };
        assert!(dropped(true, &button("Populate")) && dropped(true, &button("populate")));
        assert!(!dropped(false, &button("Populate")), "only the xanim editor drops it");
        assert!(!dropped(true, &button("Copy")));
    }

    fn run_with(written: &[(&str, &str)], error: Option<&str>) -> DeffileButtonRun {
        let mut run = DeffileButtonRun::default();
        for (k, v) in written {
            run.written.insert(k, (*v).to_owned());
        }
        run.error = error.map(str::to_owned);
        run
    }

    #[test]
    fn ap_undo_20_what_a_failed_script_wrote_before_failing_is_still_candidates() {
        let inputs = Inputs { effective: CiMap::new(), parents: None, unsaved: CiMap::new(), schema: None };
        let run = run_with(&[("a", "1"), ("b", "2")], Some("boom"));
        let writes = candidates(&run, &inputs, &|_| false);
        // Both go to one apply_step: one undo step (model_undo.rs ap_undo_20).
        assert_eq!(writes.len(), 2);
    }

    #[test]
    fn a_switch_written_with_any_text_is_one_or_zero() {
        assert!(truthy("true") && truthy("2") && !truthy("") && !truthy("0") && !truthy("FALSE"));
    }
}
