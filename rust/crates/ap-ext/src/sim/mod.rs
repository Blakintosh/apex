//! The preview simulator (`docs/plugin-abi/apex_sim.h`, AP-EXT-18, AP-EXT-19, AP-PREV-62 to 69): the one native module
//! an extension may ship, the host that asks before loading it and holds it to the header's contract, and the pure
//! pieces the recoil preview drives with it (the trigger and ADS driver, the spray trace, the readout's words).

pub mod api;
pub mod consent;
pub mod driver;
pub mod host;
pub mod image;
pub mod jobs;
pub mod module;
pub mod question;
pub mod readout;
pub mod spray;

pub use api::{ConsentRequest, Frame, ModuleBuild, Parts, Simulation, SimulatorRequest, Status};
pub use consent::ConsentStore;
pub use driver::RecoilDriver;
pub use host::{Ask, ModuleResult, Next, SimulatorHost, Waiter};
pub use image::WindowsDlls;
pub use jobs::{HashJob, Hashed, Held, OpenJob};
pub use module::{MAX_FAILURES_IN_A_ROW, NativeModule, SimulationResult};
pub use question::Question;
pub use spray::SprayTrace;

#[cfg(all(test, windows))]
mod host_tests;
