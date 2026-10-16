//! A module that passed every check (C# `NativeSimulatorModule`, `NativeSimulation`, AP-EXT-19): its exports resolved,
//! its ABI is 1 and its id is the manifest's. Every call into it is made here, with buffers Apex owns and sizes it set;
//! after each call Apex checks what it can: the guard bytes, finite output, the time it took and the floating-point
//! control state. Ten failed or slow calls in a row turn the module off until Apex restarts.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use super::api::{Frame, Parts, Simulation, Status};
use crate::ffi::{self, Exports, Guarded, Info, Input, Library, Output, SimPtr};
use crate::manifest::{Diagnostic, Problem};

/// Failed steps in a row (across a module's simulations) after which the module is off until restart.
pub const MAX_FAILURES_IN_A_ROW: u32 = 10;

/// A step slower than this held Apex's window for three frames: counted with the failures and named once.
pub const SLOW_STEP_MS: f64 = 50.0;

/// A create slower than this froze Apex's window for a second.
pub const SLOW_CREATE_MS: f64 = 1000.0;

/// What a module said to the host: a diagnostic and its technical detail, and the extensions whose status changed.
#[derive(Debug, Default)]
pub(crate) struct Reports {
    pub(crate) said: Vec<(Diagnostic, String)>,
    pub(crate) changed: Vec<String>,
}

impl Reports {
    pub(crate) fn report(&mut self, id: &str, message: String, detail: String) {
        self.said.push((Diagnostic { extension: id.to_owned(), problem: Problem::Skipped, message }, detail));
    }
}

#[derive(Default)]
struct State {
    failures_in_a_row: u32,
    turned_off: bool,
    off_note: String,
    said_slow: bool,
    said_floating_point: bool,
}

/// One simulation's pointer: null once destroyed (by its owner, or by the host closing).
pub(crate) struct Slot(Cell<Option<SimPtr>>);

/// A loaded module. Shared by the host and its simulations; `!Send`.
pub struct NativeModule {
    library: RefCell<Option<Library>>,
    exports: Exports,
    extension_id: String,
    module_version: String,
    path: PathBuf,
    sha256: String,
    state: RefCell<State>,
    live: RefCell<Vec<Rc<Slot>>>,
    reports: Rc<RefCell<Reports>>,
}

/// What a create gave: a simulation, or why there is none.
pub struct SimulationResult {
    pub simulation: Option<Box<dyn Simulation>>,
    pub status: Status,
    pub message: Option<String>,
}

fn ms_since(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

fn whole(ms: f64) -> String {
    format!("{}", ms.round())
}

impl NativeModule {
    pub(crate) fn new(
        library: Library,
        exports: Exports,
        id: &str,
        version: String,
        path: PathBuf,
        sha256: String,
        reports: Rc<RefCell<Reports>>,
    ) -> Rc<NativeModule> {
        Rc::new(NativeModule {
            library: RefCell::new(Some(library)),
            exports,
            extension_id: id.to_owned(),
            module_version: version,
            path,
            sha256,
            state: RefCell::new(State::default()),
            live: RefCell::new(Vec::new()),
            reports,
        })
    }

    pub fn extension_id(&self) -> &str {
        &self.extension_id
    }

    /// The module's own version (apex_sim_info), for logs and tooltips.
    pub fn module_version(&self) -> &str {
        &self.module_version
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// The SHA-256 of the file Apex loaded, lower-case hex: what consent was given for.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// True once the module failed too often (or wrote past what it was given) and was turned off for the session.
    pub fn is_turned_off(&self) -> bool {
        self.state.borrow().turned_off
    }

    pub(crate) fn off_note(&self) -> String {
        self.state.borrow().off_note.clone()
    }

    /// A simulation of one weapon from its values in row order. Never panics for what the module does.
    pub fn create(self: &Rc<Self>, values: &[(String, String)]) -> SimulationResult {
        let turned_off =
            |m: &Self| SimulationResult { simulation: None, status: Status::TurnedOff, message: Some(m.off_note()) };
        if self.is_turned_off() {
            return turned_off(self);
        }
        let library = self.library.borrow();
        let Some(lib) = library.as_ref() else {
            return SimulationResult { simulation: None, status: Status::None, message: None };
        };
        let mut err = Guarded::<[u8; ffi::ERROR_CAPACITY]>::zeroed();
        let fp = ffi::fp_state();
        let started = Instant::now();
        let sim = self.exports.create(lib, values, &mut err);
        let fp_changed = ffi::fp_restore(fp);
        let ms = ms_since(started);
        if !err.canary_intact() {
            self.turn_off("it wrote past the end of the message space Apex gave it");
            // What it made is never used, but its memory is its own to free.
            if let Some(sim) = sim {
                self.exports.destroy(lib, sim);
            }
            return turned_off(self);
        }
        let slow = ms > SLOW_CREATE_MS;
        if slow {
            self.say_slow(&format!(
                "took {} ms to start a simulation; create should take well under a second, since Apex's window \
                 waits for it",
                whole(ms)
            ));
        }
        if fp_changed {
            self.say_floating_point();
        }
        if fp_changed || slow {
            let last = if fp_changed {
                "a create that changed the floating-point settings".to_owned()
            } else {
                format!("a create that took {} ms", whole(ms))
            };
            if self.counted(&last) {
                if let Some(sim) = sim {
                    self.exports.destroy(lib, sim);
                }
                return turned_off(self);
            }
        }
        let Some(sim) = sim else {
            let why = ffi::shown_text(&err.value);
            let id = &self.extension_id;
            return SimulationResult {
                simulation: None,
                status: Status::Loaded,
                message: Some(if why.is_empty() {
                    format!("{id} can't preview this weapon.")
                } else {
                    format!("{id} can't preview this weapon: {why}")
                }),
            };
        };
        let slot = Rc::new(Slot(Cell::new(Some(sim))));
        self.live.borrow_mut().push(slot.clone());
        let simulation =
            NativeSimulation { module: self.clone(), slot, input: Guarded::zeroed(), output: Guarded::zeroed() };
        SimulationResult { simulation: Some(Box::new(simulation)), status: Status::Loaded, message: None }
    }

    fn reset(&self, sim: SimPtr) {
        if self.is_turned_off() {
            return;
        }
        let library = self.library.borrow();
        let Some(lib) = library.as_ref() else { return };
        let fp = ffi::fp_state();
        self.exports.reset(lib, sim);
        if ffi::fp_restore(fp) {
            self.say_floating_point();
            self.counted("a reset that changed the floating-point settings");
        }
    }

    fn step(&self, sim: SimPtr, input: &mut Guarded<Input>, output: &mut Guarded<Output>) -> Frame {
        if self.is_turned_off() {
            return Frame::failed(self.off_note());
        }
        let library = self.library.borrow();
        let Some(lib) = library.as_ref() else { return Frame::failed("This simulation was closed.") };
        output.clear();
        output.value.size = size_of::<Output>() as u32;
        let fp = ffi::fp_state();
        let started = Instant::now();
        let result = self.exports.step(lib, sim, input, output);
        let fp_changed = ffi::fp_restore(fp);
        let ms = ms_since(started);
        drop(library);
        if !output.canary_intact() {
            self.turn_off("it wrote past the end of the output Apex gave it");
            return Frame::failed(self.off_note());
        }
        if fp_changed {
            self.say_floating_point();
            return self
                .failure("The preview module changed the floating-point settings and didn't put them back; Apex did.");
        }
        let out = &output.value;
        let note = ffi::shown_text(&out.note);
        if result != 0 {
            return self.failure(if note.is_empty() {
                "The preview module reported a problem with this step."
            } else {
                &note
            });
        }
        let supported = Parts(out.supported & Parts::ALL.0);
        let part = |p: Parts, v: [f32; 3]| if supported.intersects(p) { v } else { [0.0; 3] };
        let frame = Frame {
            ok: true,
            supported,
            view_angles: part(Parts::VIEW_ANGLES, out.view_angles),
            view_origin: part(Parts::VIEW_ORIGIN, out.view_origin),
            gun_angles: part(Parts::GUN_ANGLES, out.gun_angles),
            gun_origin: part(Parts::GUN_ORIGIN, out.gun_origin),
            note,
        };
        let finite = [frame.view_angles, frame.view_origin, frame.gun_angles, frame.gun_origin]
            .iter()
            .all(|v| v.iter().all(|x| x.is_finite()));
        if !finite {
            return self.failure("The preview module returned motion that isn't a number.");
        }
        if ms > SLOW_STEP_MS {
            // Drawn, but counted with the failures, and named once.
            self.say_slow(&format!(
                "took {} ms for one step; a step should take about a millisecond, since Apex's window waits for it",
                whole(ms)
            ));
            return if self.counted(&format!("a step that took {} ms", whole(ms))) {
                Frame::failed(self.off_note())
            } else {
                frame
            };
        }
        self.state.borrow_mut().failures_in_a_row = 0;
        frame
    }

    /// A call that returned but broke the header's rules: counted with the failed steps; true when that turned it off.
    fn counted(&self, last: &str) -> bool {
        let n = {
            let mut s = self.state.borrow_mut();
            s.failures_in_a_row += 1;
            s.failures_in_a_row
        };
        if n < MAX_FAILURES_IN_A_ROW {
            return false;
        }
        self.turn_off(&format!(
            "it was too slow, failed or broke the interface's rules {MAX_FAILURES_IN_A_ROW} times in a row (the last: {last})"
        ));
        true
    }

    /// A failed step; ten in a row turn the module off.
    fn failure(&self, note: &str) -> Frame {
        let n = {
            let mut s = self.state.borrow_mut();
            s.failures_in_a_row += 1;
            s.failures_in_a_row
        };
        if n >= MAX_FAILURES_IN_A_ROW {
            self.turn_off(&format!(
                "it failed {MAX_FAILURES_IN_A_ROW} steps in a row (the last: {})",
                note.trim_end_matches('.')
            ));
            return Frame::failed(self.off_note());
        }
        Frame::failed(note)
    }

    fn turn_off(&self, why: &str) {
        {
            let mut s = self.state.borrow_mut();
            if s.turned_off {
                return;
            }
            s.turned_off = true;
            s.off_note = format!(
                "Apex turned off the {} preview module until it restarts. Editing and saving work as usual.",
                self.extension_id
            );
        }
        let mut reports = self.reports.borrow_mut();
        reports.report(
            &self.extension_id,
            format!("Apex turned off its preview module until it restarts: {why}."),
            self.detail(),
        );
        reports.changed.push(self.extension_id.clone());
    }

    fn detail(&self) -> String {
        format!("{}\nSHA-256 {}", self.path.display(), self.sha256)
    }

    /// A call that returned but broke the header's rules (too slow, the floating-point state): said once per kind.
    fn fault(&self, what: &str) {
        let file = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.reports.borrow_mut().report(
            &self.extension_id,
            format!(
                "its preview module {file} {what}. Apex keeps using it; {MAX_FAILURES_IN_A_ROW} slow or failed steps \
                 in a row turn it off."
            ),
            self.detail(),
        );
    }

    fn say_slow(&self, what: &str) {
        if std::mem::replace(&mut self.state.borrow_mut().said_slow, true) {
            return;
        }
        self.fault(what);
    }

    fn say_floating_point(&self) {
        if std::mem::replace(&mut self.state.borrow_mut().said_floating_point, true) {
            return;
        }
        self.fault(
            "changed Apex's floating-point settings (rounding or flush-to-zero) and didn't put them back; Apex did",
        );
    }

    fn destroy(&self, slot: &Slot) {
        let Some(sim) = slot.0.take() else { return };
        self.live.borrow_mut().retain(|s| !std::ptr::eq(&**s, slot));
        let library = self.library.borrow();
        let Some(lib) = library.as_ref() else { return };
        // A module turned off for writing out of bounds is still asked to free its own memory.
        let fp = ffi::fp_state();
        self.exports.destroy(lib, sim);
        if ffi::fp_restore(fp) && !self.is_turned_off() {
            drop(library);
            self.say_floating_point();
            self.counted("a destroy that changed the floating-point settings");
        }
    }

    /// Host shutdown: destroys what the previews left alive, then frees the module, so it is idle before it goes.
    pub(crate) fn close(&self) {
        let live: Vec<Rc<Slot>> = self.live.borrow().clone();
        for slot in live {
            self.destroy(&slot);
        }
        self.library.borrow_mut().take();
    }

    /// How many simulations of this module are alive.
    pub fn live_count(&self) -> usize {
        self.live.borrow().len()
    }

    /// `apex_sim_abi_version` and `apex_sim_info` of a freshly loaded module: its ABI and the id and version it gives,
    /// or why it can't be used.
    pub(crate) fn describe(lib: &Library, exports: &Exports, fp: u32) -> Result<(u32, String, String), String> {
        let abi = exports.abi_version(lib);
        if ffi::fp_restore(fp) {
            return Err(
                "changed Apex's floating-point settings in apex_sim_abi_version (Apex put them back)".to_owned()
            );
        }
        if abi != 1 {
            return Err(format!("is built for version {abi} of Apex's preview interface; this Apex knows version 1"));
        }
        let mut info = Guarded::<Info>::zeroed();
        info.value.size = size_of::<Info>() as u32;
        let ok = exports.info(lib, &mut info);
        if ffi::fp_restore(fp) {
            return Err("changed Apex's floating-point settings in apex_sim_info (Apex put them back)".to_owned());
        }
        if !info.canary_intact() {
            return Err("wrote past the end of the space Apex gave it".to_owned());
        }
        if ok != 0 {
            return Err(format!("reported a problem describing itself (apex_sim_info returned {ok})"));
        }
        if info.value.abi != abi {
            return Err(format!(
                "says it is built for version {abi} of Apex's preview interface, but apex_sim_info says version {}",
                info.value.abi
            ));
        }
        Ok((abi, ffi::raw_text(&info.value.id), ffi::shown_text(&info.value.version)))
    }
}

/// One `apex_sim` object, with its input and output buffers made once and reused for every step. Dropping it destroys
/// the simulation in the module.
pub struct NativeSimulation {
    module: Rc<NativeModule>,
    slot: Rc<Slot>,
    input: Box<Guarded<Input>>,
    output: Box<Guarded<Output>>,
}

impl Simulation for NativeSimulation {
    fn extension_id(&self) -> &str {
        &self.module.extension_id
    }

    fn is_alive(&self) -> bool {
        self.slot.0.get().is_some() && !self.module.is_turned_off()
    }

    /// After close (or the host's shutdown) a call is a no-op, never a call into a module that may be gone.
    fn reset(&mut self) {
        if let Some(sim) = self.slot.0.get() {
            self.module.reset(sim);
        }
    }

    fn step(&mut self, dt: f32, ads: f32, shots: u32) -> Frame {
        let Some(sim) = self.slot.0.get() else { return Frame::failed("This simulation was closed.") };
        if dt <= 0.0 || !dt.is_finite() {
            return Frame::failed("A step needs a time above zero.");
        }
        self.input.value = Input {
            size: size_of::<Input>() as u32,
            dt,
            ads: if ads.is_finite() { ads.clamp(0.0, 1.0) } else { 0.0 },
            shots,
            reserved: 0,
        };
        self.module.step(sim, &mut self.input, &mut self.output)
    }
}

impl Drop for NativeSimulation {
    fn drop(&mut self) {
        self.module.destroy(&self.slot);
    }
}
