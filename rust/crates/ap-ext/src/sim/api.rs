//! What the preview and the simulator host share (C# `SimulatorApi`): the parts a module computes, one step's motion,
//! a simulation, a module's status, and the question asked before a module is loaded.

use std::sync::Arc;
use std::time::SystemTime;

use crate::manifest::Manifest;

/// The parts of the motion a module computed (apex_sim.h's `APEX_SIM_*` bits).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Parts(pub u32);

impl Parts {
    pub const NONE: Parts = Parts(0);
    pub const VIEW_ANGLES: Parts = Parts(1);
    pub const VIEW_ORIGIN: Parts = Parts(1 << 1);
    pub const GUN_ANGLES: Parts = Parts(1 << 2);
    pub const GUN_ORIGIN: Parts = Parts(1 << 3);
    pub const ALL: Parts = Parts(0b1111);

    pub fn contains(self, other: Parts) -> bool {
        self.0 & other.0 == other.0 && other.0 != 0
    }

    pub fn intersects(self, other: Parts) -> bool {
        self.0 & other.0 != 0
    }

    /// The parts of ALL this lacks.
    pub fn missing(self) -> Parts {
        Parts(Parts::ALL.0 & !self.0)
    }
}

/// x, y, z (pitch, yaw, roll for angles).
pub type Vec3 = [f32; 3];

/// One step's motion, in the engine's viewmodel space (degrees, inches), added to the pose the preview already draws:
/// view* moves the camera, gun* only the viewmodel. A part not in `supported` is zero and must not be drawn as if it
/// were computed. A failed step (`ok` false) supports nothing and its note says what went wrong.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frame {
    pub ok: bool,
    pub supported: Parts,
    pub view_angles: Vec3,
    pub view_origin: Vec3,
    pub gun_angles: Vec3,
    pub gun_origin: Vec3,
    pub note: String,
}

impl Frame {
    pub fn failed(note: impl Into<String>) -> Frame {
        Frame { note: note.into(), ..Frame::default() }
    }
}

/// One weapon's simulation (an `apex_sim` object). A native one is `!Send`: it lives and is called on the thread
/// that made it, as the ABI promises modules one thread.
pub trait Simulation {
    fn extension_id(&self) -> &str;

    /// False once closed, or once its module was turned off for the session (every step then fails).
    fn is_alive(&self) -> bool;

    /// Back to the state right after it was created (a fresh burst).
    fn reset(&mut self);

    /// `dt`: seconds since the previous step (a step of 0 or less isn't sent). `ads`: 0 hip, 1 aimed (clamped).
    /// `shots`: rounds fired at the start of this step.
    fn step(&mut self, dt: f32, ads: f32, shots: u32) -> Frame;
}

/// Where a module stands this session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    /// The extension names no module.
    None,
    /// Nothing has asked for it yet: not hashed, not loaded.
    NotLoaded,
    /// Being hashed, asked about or loaded.
    Pending,
    Loaded,
    /// The user chose "Don't load" for this build of the module (remembered by its hash).
    Declined,
    /// It couldn't be used: missing, not a 64-bit DLL, another ABI, the wrong id, an export missing.
    Failed,
    /// It loaded but kept failing, so it is off until Apex restarts.
    TurnedOff,
}

/// What a preview asks for: one extension's module, with the asset's values of that extension's keys as the form shows
/// them (own, else inherited, else the default), raw, in row order; a record list as its numbered keys, rows 1..N.
#[derive(Debug, Clone)]
pub struct SimulatorRequest {
    pub extension: Arc<Manifest>,
    pub values: Vec<(String, String)>,
}

/// A build of a module the user answered for; size and time are unknown for answers kept by Apex 0.2.0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleBuild {
    pub sha256: String,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub answered: SystemTime,
}

/// What the user is asked before a module is loaded for the first time, or after its file changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentRequest {
    pub extension_id: String,
    pub extension_version: String,
    pub module_path: std::path::PathBuf,
    pub sha256: String,
    /// The user answered for another build of this extension's module before (or the file changed while loading).
    pub changed: bool,
    /// The file's length in bytes, as hashed.
    pub size: u64,
    /// The file's last write time, as hashed.
    pub modified: Option<SystemTime>,
    /// The build answered for most recently, when `changed`: what the question compares with.
    pub previous: Option<ModuleBuild>,
}
