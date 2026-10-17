//! The window's extension preview modules, as the recoil preview asks for them (C# `MainViewModel.Simulators` and
//! `ModuleQuestions`, AP-PREV-03, -68, AP-EXT-18): one [`SimulatorHost`] per window, driven on the UI thread — the hash
//! and the held open run on the background executor — and the module's question asked in place, in every recoil preview
//! that waits for that extension, never as a dialog that takes the keyboard. A question lasts only while something
//! waits for it: withdrawn, it closes with no answer and nothing is remembered.

use std::sync::Arc;

use ap_ext::manifest::Manifest;
use ap_ext::sim::{ConsentStore, ModuleResult, Next, Question, SimulationResult, SimulatorHost, Waiter};
use titanium::prelude::*;

use super::Hub;
use super::subjects::Kind;
use crate::guard::GuardedSpawn as _;

/// A question on screen.
pub struct OpenQuestion {
    pub extension: Arc<Manifest>,
    pub id: u64,
    pub question: Question,
    /// Details expanded.
    pub details: bool,
}

pub struct Sims {
    host: SimulatorHost,
    questions: Vec<OpenQuestion>,
    next_waiter: u64,
}

/// Local wall-clock time for the question's dates.
fn local(t: std::time::SystemTime) -> ap_ext::sim::question::Civil {
    use chrono::{Datelike as _, Timelike as _};
    let dt: chrono::DateTime<chrono::Local> = t.into();
    (i64::from(dt.year()), dt.month(), dt.day(), dt.hour(), dt.minute())
}

impl Sims {
    fn new() -> Sims {
        // Answers stay on this machine (`%LOCALAPPDATA%\Apex`, or the settings folder a harness names).
        let folder = ap_files::settings::DataEnv::from_system().folders().map(|f| f.local);
        Sims { host: SimulatorHost::new(ConsentStore::in_folder(folder.as_deref()), None), questions: Vec::new(), next_waiter: 0 }
    }
}

impl Hub {
    fn sims(&mut self) -> &mut Sims {
        self.sims.get_or_insert_with(Sims::new)
    }

    /// A new waiter id for a recoil preview (withdrawn when it closes).
    pub(crate) fn new_waiter(&mut self) -> u64 {
        let s = self.sims();
        s.next_waiter += 1;
        s.next_waiter
    }

    pub(crate) fn module_status(&mut self, extension: &Manifest) -> ap_ext::sim::Status {
        self.sims().host.status_of(extension)
    }

    pub(crate) fn module_message(&mut self, extension: &Manifest) -> Option<String> {
        self.sims().host.message_of(extension)
    }

    /// The extension's module now (`Some`), or `None` while it is being hashed, asked about or opened: every recoil
    /// preview hears [`super::pane::Pane::module_changed`] when it settles. `reconsider` is "Load module…".
    pub(crate) fn module_for(&mut self, extension: &Arc<Manifest>, waiter: u64, reconsider: bool, cx: &mut Context<Self>) -> Option<ModuleResult> {
        let next = if reconsider {
            self.sims().host.reconsider(extension, Waiter::Bounded(waiter))
        } else {
            self.sims().host.request(extension, Waiter::Bounded(waiter))
        };
        // The caller applies this answer itself; telling every preview again would call it back, and a declined module
        // (nothing to create) would ask again for ever.
        self.drive(extension.clone(), next, false, cx)
    }

    /// A simulation from a loaded module.
    pub(crate) fn create_simulation(&mut self, module: &std::rc::Rc<ap_ext::sim::module::NativeModule>, values: &[(String, String)]) -> SimulationResult {
        self.sims().host.create(module, values)
    }

    /// `announce`: when it settles, every recoil preview hears of it (an answer that comes back by itself; not one handed
    /// straight to the preview that asked).
    fn drive(&mut self, extension: Arc<Manifest>, next: Next, announce: bool, cx: &mut Context<Self>) -> Option<ModuleResult> {
        match next {
            Next::Hash(job) => {
                let work = cx.guarded_spawn(move || job.run());
                cx.spawn(async move |hub, cx| {
                    let result = work.await.unwrap_or_else(|| Err("couldn't be read".into()));
                    hub.update(cx, |h, cx| {
                        let next = h.sims().host.hashed(&extension, result);
                        h.drive(extension, next, true, cx);
                    })
                    .ok();
                })
                .detach(); // detach: one step; its answer comes back to the host
                None
            }
            Next::Open(job) => {
                let work = cx.guarded_spawn(move || job.run());
                cx.spawn(async move |hub, cx| {
                    let result = work.await.unwrap_or_else(|| Err("couldn't be opened".into()));
                    hub.update(cx, |h, cx| {
                        let next = h.sims().host.opened(&extension, result);
                        h.drive(extension, next, true, cx);
                    })
                    .ok();
                })
                .detach(); // detach: one step; its answer comes back to the host
                None
            }
            Next::Ask(ask) => {
                let question = Question::of(&ask.request, &local);
                let s = self.sims();
                s.questions.retain(|q| !q.extension.id.eq_ignore_ascii_case(&extension.id));
                s.questions.push(OpenQuestion { extension, id: ask.id, question, details: false });
                self.weapon_panes_changed(None, cx);
                None
            }
            Next::Waiting => None,
            Next::Done(result) => {
                if announce {
                    self.weapon_panes_changed(Some(extension.id.clone()), cx);
                }
                Some(result)
            }
        }
    }

    /// The question about `extension_id`'s module, while it is open.
    pub(crate) fn question_for(&self, extension_id: &str) -> Option<&OpenQuestion> {
        self.sims.as_ref()?.questions.iter().find(|q| q.extension.id.eq_ignore_ascii_case(extension_id))
    }

    pub(crate) fn toggle_question_details(&mut self, extension_id: &str, cx: &mut Context<Self>) {
        if let Some(q) = self.sims().questions.iter_mut().find(|q| q.extension.id.eq_ignore_ascii_case(extension_id)) {
            q.details = !q.details;
        }
        self.weapon_panes_changed(None, cx);
    }

    /// Load (`Some(true)`), Don't load (`Some(false)`) or gone unanswered (`None`).
    pub(crate) fn answer_question(&mut self, extension_id: &str, answer: Option<bool>, cx: &mut Context<Self>) {
        let s = self.sims();
        let Some(at) = s.questions.iter().position(|q| q.extension.id.eq_ignore_ascii_case(extension_id)) else { return };
        let q = s.questions.remove(at);
        // Off the screen before the answer runs the load: a question never outlives its answer.
        self.weapon_panes_changed(None, cx);
        let next = self.sims().host.answer(&q.extension, q.id, answer);
        self.drive(q.extension, next, true, cx);
    }

    /// A recoil preview closed: it stops waiting, and a question nobody waits for any more goes.
    pub(crate) fn withdraw(&mut self, extension: &Arc<Manifest>, waiter: u64, cx: &mut Context<Self>) {
        let Some(sims) = self.sims.as_mut() else { return };
        if let Some(next) = sims.host.withdraw(extension, waiter) {
            sims.questions.retain(|q| !q.extension.id.eq_ignore_ascii_case(&extension.id));
            self.drive(extension.clone(), next, true, cx);
        }
    }

    /// Tells every recoil preview (later, outside whatever update is running) that a question opened or closed, or that
    /// `settled`'s module came to a state.
    fn weapon_panes_changed(&self, settled: Option<String>, cx: &mut Context<Self>) {
        let panes: Vec<_> = self.all_panes();
        cx.defer(move |cx| {
            for p in panes {
                if p.read(cx).kind != Kind::Weapon {
                    continue;
                }
                p.update(cx, |p, cx| {
                    if let Some(id) = &settled {
                        p.module_changed(id, cx);
                    }
                    cx.notify();
                });
            }
        });
    }

    /// App exit: every simulation goes, then the modules.
    /// Exit (AP-BOOT-21): no window will be opened again, and the simulators close.
    pub(crate) fn exit(&mut self) {
        self.exiting = true;
        self.close_sims();
    }

    pub(crate) fn close_sims(&mut self) {
        if let Some(s) = self.sims.as_mut() {
            s.host.close();
        }
    }
}
