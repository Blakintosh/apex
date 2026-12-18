//! Loads extensions' preview modules when, and only when, a preview first asks for one (C# `SimulatorHost`,
//! AP-EXT-18, AP-EXT-19): never at startup, never on the save path. Per module, once a session: check the path again,
//! hash the file, ask the user unless they answered for that hash, then load exactly the file that was hashed, by the
//! path Windows reports for the held file, refusing one that needs any DLL but Windows' own; check its exports, ABI and
//! id. Every failure is a plain sentence, never a panic.
//!
//! The C# awaited the hash, the question and the held open. Here the host is a state machine the app drives: each call
//! returns the [`Next`] thing to do. Hashing and opening are [`HashJob`] and [`OpenJob`], `Send`, for the app's
//! background executor; the question is the app's to ask, in the weapon preview, and its answer comes back through
//! [`SimulatorHost::answer`]. Loading and every call into a module happen on the host's own thread: the host and
//! everything it hands out are `!Send`, so the compiler, not a runtime check, keeps modules on one thread.
//!
//! A crash inside a module can't be caught, so `before_native_call` (the app flushes the session journal) runs before
//! a module is loaded and before every create.
//!
//! ```compile_fail
//! // A module's host can't go to another thread.
//! fn send<T: Send>(_: T) {}
//! send(ap_ext::sim::SimulatorHost::new(ap_ext::sim::ConsentStore::new(None), None));
//! ```

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use ap_gdf::ci::CiMap;

use super::api::{ConsentRequest, SimulatorRequest, Status};
use super::consent::ConsentStore;
use super::image::WindowsDlls;
use super::jobs::{HashJob, Hashed, Held, OpenJob, describe};
use super::module::{NativeModule, Reports, SimulationResult};
use crate::ffi::{self, Library};
use crate::loader::check_module_path;
use crate::manifest::{Diagnostic, Manifest};
use crate::text::displayable;

/// Who waits for a module: a preview that can stop waiting (and withdraw the question when it closes), or an ask that
/// can't (it keeps the question until it is answered).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waiter {
    Bounded(u64),
    Unbounded,
}

/// A module, or why there isn't one (`message`: one plain sentence, fit to show beside the preview).
#[derive(Clone)]
pub struct ModuleResult {
    pub module: Option<Rc<NativeModule>>,
    pub status: Status,
    pub message: Option<String>,
}

impl ModuleResult {
    fn of(status: Status, message: Option<String>) -> Self {
        ModuleResult { module: None, status, message }
    }
}

/// The question to ask, with its id for the answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub id: u64,
    pub request: ConsentRequest,
}

/// What to do next.
pub enum Next {
    /// Hash the file off this thread ([`HashJob::run`]) and hand the result to [`SimulatorHost::hashed`].
    Hash(HashJob),
    /// Ask the user; answer with [`SimulatorHost::answer`].
    Ask(Ask),
    /// Open, hold and hash the file off this thread ([`OpenJob::run`]); hand it to [`SimulatorHost::opened`].
    Open(OpenJob),
    /// An open is under way for another ask: its result comes as a status change.
    Waiting,
    Done(ModuleResult),
}

/// Who is waiting on an open, and how far it got.
struct Pending {
    attempt: u32,
    waiters: Vec<u64>,
    unbounded: bool,
    hashed: Option<Hashed>,
    question: Option<u64>,
}

struct Entry {
    status: Status,
    message: Option<String>,
    module: Option<Rc<NativeModule>>,
    /// A library loaded and then refused (an export missing, another ABI): kept until the host goes, never freed early.
    kept: Option<Library>,
    /// The hash last answered "Don't load" for, so asking again can forget it.
    declined: Option<String>,
    pending: Option<Pending>,
}

impl Entry {
    fn new() -> Self {
        Entry { status: Status::NotLoaded, message: None, module: None, kept: None, declined: None, pending: None }
    }
}

/// The window's preview modules.
pub struct SimulatorHost {
    store: ConsentStore,
    before_native_call: Option<Box<dyn FnMut()>>,
    entries: CiMap<Entry>,
    reports: Rc<RefCell<Reports>>,
    diagnostics: Vec<Diagnostic>,
    windows: Arc<WindowsDlls>,
    next_question: u64,
    closed: bool,
}

impl SimulatorHost {
    /// `before_native_call` runs just before a module is loaded and before every create.
    pub fn new(store: ConsentStore, before_native_call: Option<Box<dyn FnMut()>>) -> Self {
        Self::with_windows(store, before_native_call, Arc::new(WindowsDlls::of_this_computer()))
    }

    pub fn with_windows(
        store: ConsentStore,
        before_native_call: Option<Box<dyn FnMut()>>,
        windows: Arc<WindowsDlls>,
    ) -> Self {
        SimulatorHost {
            store,
            before_native_call,
            entries: CiMap::new(),
            reports: Rc::new(RefCell::new(Reports::default())),
            diagnostics: Vec::new(),
            windows,
            next_question: 0,
            closed: false,
        }
    }

    pub fn store(&mut self) -> &mut ConsentStore {
        &mut self.store
    }

    /// Every diagnostic said this session (a module failing to load, slow, turned off), in order.
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        let mut all = self.diagnostics.clone();
        all.extend(self.reports.borrow().said.iter().map(|(d, _)| d.clone()));
        all
    }

    /// What was said since the last call, with the technical detail for a tooltip (once per module and session).
    pub fn take_reports(&mut self) -> Vec<(Diagnostic, String)> {
        let said = std::mem::take(&mut self.reports.borrow_mut().said);
        self.diagnostics.extend(said.iter().map(|(d, _)| d.clone()));
        said
    }

    /// Extensions whose module changed status since the last call: a preview showing one asks again.
    pub fn take_status_changes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.reports.borrow_mut().changed)
    }

    /// The alert the app shows for a report (C# `MainViewModel.Simulators`).
    pub fn alert_text(d: &Diagnostic) -> String {
        format!("The {} extension: {} Editing and saving work as usual.", d.extension, d.message)
    }

    pub fn status_of(&self, extension: &Manifest) -> Status {
        if extension.simulator.is_none() {
            return Status::None;
        }
        match self.entries.get(&extension.id) {
            None => Status::NotLoaded,
            Some(e) if e.module.as_ref().is_some_and(|m| m.is_turned_off()) => Status::TurnedOff,
            Some(e) => e.status,
        }
    }

    /// The plain sentence for the module's status (`None` while there's nothing to say).
    pub fn message_of(&self, extension: &Manifest) -> Option<String> {
        let e = self.entries.get(&extension.id)?;
        match &e.module {
            Some(m) if m.is_turned_off() => Some(m.off_note()),
            _ => e.message.clone(),
        }
    }

    /// The extension's module: loaded already, or the first step to load it. Asks made while one is under way share it.
    pub fn request(&mut self, extension: &Manifest, waiter: Waiter) -> Next {
        if self.closed || extension.simulator.is_none() {
            return Next::Done(ModuleResult::of(Status::None, None));
        }
        if self.entries.get(&extension.id).is_none() {
            self.entries.insert(&extension.id, Entry::new());
        }
        let status = self.status_of(extension);
        let message = self.message_of(extension);
        let Some(e) = self.entries.get_mut(&extension.id) else {
            return Next::Done(ModuleResult::of(Status::None, None));
        };
        match status {
            Status::Pending => {
                if let Some(p) = e.pending.as_mut() {
                    wait(p, waiter);
                }
                Next::Waiting
            }
            Status::Loaded => {
                Next::Done(ModuleResult { module: e.module.clone(), status: Status::Loaded, message: None })
            }
            Status::NotLoaded => {
                e.status = Status::Pending;
                let mut p = Pending { attempt: 0, waiters: Vec::new(), unbounded: false, hashed: None, question: None };
                wait(&mut p, waiter);
                e.pending = Some(p);
                self.start_attempt(extension)
            }
            other => Next::Done(ModuleResult::of(other, message)),
        }
    }

    /// "Load module…" beside a preview that is off because the user declined, or because the file couldn't be used:
    /// forgets the answer for that build and asks again. A module that loaded stays as it is.
    pub fn reconsider(&mut self, extension: &Manifest, waiter: Waiter) -> Next {
        let forget = self.entries.get(&extension.id).and_then(|e| {
            let loaded = e.module.is_some() || e.kept.is_some();
            (!loaded && matches!(e.status, Status::Declined | Status::Failed)).then(|| e.declined.clone())
        });
        if let Some(declined) = forget {
            if let Some(sha) = declined {
                self.store.forget(&extension.id, &sha);
            }
            self.entries.remove(&extension.id);
        }
        self.request(extension, waiter)
    }

    fn start_attempt(&mut self, extension: &Manifest) -> Next {
        let Some(module) = extension.simulator.clone() else {
            return self.finish(extension, ModuleResult::of(Status::None, None));
        };
        if let Some(problem) = check_module_path(&module.folder, &module.module) {
            return self.fail(extension, problem, &module.full_path.to_string_lossy());
        }
        Next::Hash(HashJob { module, windows: self.windows.clone() })
    }

    /// The hash came back.
    pub fn hashed(&mut self, extension: &Manifest, result: Result<Hashed, String>) -> Next {
        if self.closed {
            return Next::Done(ModuleResult::of(Status::None, None));
        }
        let path = extension.simulator.as_ref().map(|m| m.full_path.clone()).unwrap_or_default();
        let file = match result {
            Ok(f) => f,
            Err(problem) => return self.fail(extension, &problem, &path.to_string_lossy()),
        };
        let attempt = self.pending(extension).map_or(0, |p| p.attempt);
        match self.store.answer_for(&extension.id, &file.sha256) {
            Some(answer) => {
                if let Some(p) = self.pending(extension) {
                    p.hashed = Some(file.clone());
                }
                self.answered(extension, &file, answer)
            }
            None => {
                let previous = self.store.last_other_build(&extension.id, &file.sha256);
                let request = ConsentRequest {
                    extension_id: extension.id.clone(),
                    extension_version: extension.version.clone(),
                    module_path: path,
                    sha256: file.sha256.clone(),
                    changed: attempt > 0 || previous.is_some(),
                    size: file.size,
                    modified: file.modified,
                    previous,
                };
                self.next_question += 1;
                let id = self.next_question;
                if let Some(p) = self.pending(extension) {
                    p.hashed = Some(file);
                    p.question = Some(id);
                }
                Next::Ask(Ask { id, request })
            }
        }
    }

    /// The user's answer to question `question`: `Some(true)` Load, `Some(false)` Don't load (both remembered for this
    /// hash), `None` no answer (the question went away), which is remembered nowhere. An answer to a question that has
    /// gone does nothing.
    pub fn answer(&mut self, extension: &Manifest, question: u64, answer: Option<bool>) -> Next {
        let Some(p) = self.pending(extension).filter(|p| p.question == Some(question)) else { return Next::Waiting };
        p.question = None;
        let Some(file) = p.hashed.clone() else { return Next::Waiting };
        if self.closed {
            return Next::Done(ModuleResult::of(Status::None, None));
        }
        let Some(answer) = answer else {
            let message = format!("The {} preview module isn't loaded yet.", extension.id);
            return self.finish(extension, ModuleResult::of(Status::NotLoaded, Some(message)));
        };
        let path = extension.simulator.as_ref().map(|m| m.full_path.clone()).unwrap_or_default();
        self.store.remember(
            &extension.id,
            &file.sha256,
            answer,
            &path,
            (Some(file.size), file.modified),
            SystemTime::now(),
        );
        self.answered(extension, &file, answer)
    }

    fn answered(&mut self, extension: &Manifest, file: &Hashed, answer: bool) -> Next {
        if !answer {
            if let Some(e) = self.entries.get_mut(&extension.id) {
                e.declined = Some(file.sha256.clone());
            }
            let message = format!("The {} preview module isn't loaded: you chose not to load it.", extension.id);
            return self.finish(extension, ModuleResult::of(Status::Declined, Some(message)));
        }
        let Some(module) = extension.simulator.clone() else {
            return self.finish(extension, ModuleResult::of(Status::None, None));
        };
        Next::Open(OpenJob { module, windows: self.windows.clone() })
    }

    /// Every preview waiting on the question stopped waiting (closed): the question is withdrawn and nothing is
    /// remembered. `Some` when that ended the open.
    pub fn withdraw(&mut self, extension: &Manifest, waiter: u64) -> Option<Next> {
        let p = self.pending(extension)?;
        p.waiters.retain(|&w| w != waiter);
        if !p.waiters.is_empty() || p.unbounded {
            return None;
        }
        let question = p.question?;
        Some(self.answer(extension, question, None))
    }

    /// The held file came back: load it if it is the file answered for.
    pub fn opened(&mut self, extension: &Manifest, result: Result<Held, String>) -> Next {
        if self.closed {
            return Next::Done(ModuleResult::of(Status::None, None));
        }
        let path = extension.simulator.as_ref().map(|m| m.full_path.clone()).unwrap_or_default();
        let held = match result {
            Ok(h) => h,
            Err(problem) => return self.fail(extension, &problem, &path.to_string_lossy()),
        };
        let (attempt, sha) = match self.pending(extension) {
            Some(p) => (p.attempt, p.hashed.as_ref().map(|h| h.sha256.clone()).unwrap_or_default()),
            None => return Next::Waiting,
        };
        if held.sha256 != sha {
            // A file that changes between the question and the load is asked about again, once.
            if attempt == 0 {
                if let Some(p) = self.pending(extension) {
                    p.attempt = 1;
                }
                drop(held);
                return self.start_attempt(extension);
            }
            return self.fail(extension, "kept changing while Apex was loading it", &path.to_string_lossy());
        }
        let result = self.load(extension, &sha, &held.final_path);
        drop(held);
        result
    }

    fn load(&mut self, extension: &Manifest, sha: &str, final_path: &Path) -> Next {
        let path = extension.simulator.as_ref().map(|m| m.full_path.clone()).unwrap_or_default();
        let shown = path.to_string_lossy().into_owned();
        if let Some(f) = self.before_native_call.as_mut() {
            f();
        }
        let fp = ffi::fp_state();
        let loaded = Library::load(final_path);
        let fp_changed = ffi::fp_restore(fp);
        let lib = match loaded {
            Ok(lib) => lib,
            Err(code) => {
                let os = std::io::Error::from_raw_os_error(i32::try_from(code).unwrap_or(0));
                return self.fail(extension, &describe(code), &format!("{shown}\nWin32 error {code}: {os}"));
            }
        };
        if fp_changed {
            self.keep(extension, lib);
            return self.fail(
                extension,
                "changed Apex's floating-point settings while loading (Apex put them back)",
                &shown,
            );
        }
        let exports = match lib.exports() {
            Ok(x) => x,
            Err(name) => {
                self.keep(extension, lib);
                return self.fail(extension, &format!("doesn't export {name}"), &shown);
            }
        };
        let (_, id, version) = match NativeModule::describe(&lib, &exports, fp) {
            Ok(d) => d,
            Err(problem) => {
                self.keep(extension, lib);
                return self.fail(extension, &problem, &shown);
            }
        };
        // Exactly as written: the header promises no trimming, so "weapon-tech " is not weapon-tech.
        if id != extension.id {
            self.keep(extension, lib);
            let problem = if id.is_empty() {
                "doesn't say which extension it belongs to".to_owned()
            } else {
                format!("says it belongs to '{}', not {}", displayable(&id, false), extension.id)
            };
            return self.fail(extension, &problem, &shown);
        }
        let module =
            NativeModule::new(lib, exports, &extension.id, version, path, sha.to_owned(), self.reports.clone());
        if let Some(e) = self.entries.get_mut(&extension.id) {
            e.module = Some(module.clone());
        }
        self.finish(extension, ModuleResult { module: Some(module), status: Status::Loaded, message: None })
    }

    fn keep(&mut self, extension: &Manifest, lib: Library) {
        if let Some(e) = self.entries.get_mut(&extension.id) {
            e.kept = Some(lib);
        }
    }

    fn pending(&mut self, extension: &Manifest) -> Option<&mut Pending> {
        self.entries.get_mut(&extension.id)?.pending.as_mut()
    }

    fn fail(&mut self, extension: &Manifest, problem: &str, detail: &str) -> Next {
        let file = extension.simulator.as_ref().map_or("", |m| m.module.as_str()).to_owned();
        self.reports.borrow_mut().report(
            &extension.id,
            format!("its preview module {file} {problem}, so the preview is off."),
            detail.to_owned(),
        );
        let message = format!("The {} preview is off: its module {file} {problem}.", extension.id);
        self.finish(extension, ModuleResult::of(Status::Failed, Some(message)))
    }

    fn finish(&mut self, extension: &Manifest, result: ModuleResult) -> Next {
        if let Some(e) = self.entries.get_mut(&extension.id) {
            e.status = result.status;
            e.message = result.message.clone();
            e.pending = None;
        }
        self.reports.borrow_mut().changed.push(extension.id.clone());
        Next::Done(result)
    }

    /// A simulation for `request` from a loaded module: the journal hook first (create is the call that sees new values
    /// first), then the module's create.
    pub fn create(&mut self, module: &Rc<NativeModule>, values: &[(String, String)]) -> SimulationResult {
        if self.closed {
            return SimulationResult { simulation: None, status: Status::None, message: None };
        }
        if !module.is_turned_off()
            && let Some(f) = self.before_native_call.as_mut()
        {
            f();
        }
        module.create(values)
    }

    /// The whole open on this thread, the question answered by `consent` (tests, the harness; the app drives the steps
    /// itself so hashing and the question never block its window).
    pub fn get_module_blocking(
        &mut self,
        extension: &Manifest,
        consent: &mut dyn FnMut(&ConsentRequest) -> Option<bool>,
    ) -> ModuleResult {
        let mut next = self.request(extension, Waiter::Unbounded);
        loop {
            next = match next {
                Next::Hash(job) => self.hashed(extension, job.run()),
                Next::Ask(ask) => {
                    let answer = consent(&ask.request);
                    self.answer(extension, ask.id, answer)
                }
                Next::Open(job) => self.opened(extension, job.run()),
                Next::Waiting => {
                    return ModuleResult::of(self.status_of(extension), self.message_of(extension));
                }
                Next::Done(result) => return result,
            };
        }
    }

    /// [`SimulatorHost::get_module_blocking`], then the module's create.
    pub fn create_blocking(
        &mut self,
        request: &SimulatorRequest,
        consent: &mut dyn FnMut(&ConsentRequest) -> Option<bool>,
    ) -> SimulationResult {
        let module = self.get_module_blocking(&request.extension, consent);
        match module.module {
            Some(m) => self.create(&m, &request.values),
            None => SimulationResult { simulation: None, status: module.status, message: module.message },
        }
    }

    /// App exit: destroys every simulation still alive, then frees the modules. Also on drop.
    pub fn close(&mut self) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        for (_, e) in self.entries.iter() {
            if let Some(m) = &e.module {
                m.close();
            }
        }
        self.entries.clear();
    }
}

impl Drop for SimulatorHost {
    fn drop(&mut self) {
        self.close();
    }
}

fn wait(p: &mut Pending, waiter: Waiter) {
    match waiter {
        Waiter::Unbounded => p.unbounded = true,
        Waiter::Bounded(w) => {
            if !p.waiters.contains(&w) {
                p.waiters.push(w);
            }
        }
    }
}
