//! What the editor's preview pane prepares and plays (C# `Apex.Editor/Services/Preview/ToolsGfx`): the pieces with IO
//! or locks the UI crate can't hold, so the pane itself only composes them.
//!
//! - [`lookup`]: the editor's unsaved records over the install's GDTs, with versions for reuse.
//! - [`reuse`]: prepared models kept while nothing they were built from changed (AP-PREV-50).
//! - [`compose`]: a model, a material's sphere and an anim's viewmodel, prepared (AP-PREV-13, -19, -21 to -23).
//! - [`raw_anim`] and [`weapons`]: an anim's export file, and the weapons that play it; [`files`]: GDT path values to files.
//! - [`setup`]: an anim preview's camera, weapon association and viewhands trail, decided and explained.
//! - [`auto_lod`]: missing auto LODs made by Dragon (AP-PREV-20).
//! - [`image`]: image sources and caches decoded for the image view and a material's slots (AP-PREV-09 to -12).
//! - [`load`]: one preview's load on a worker thread, with the messages when it can't be drawn.
//! - [`playback`]: the anim's clock, advanced on the render thread (AP-PREV-29).
//! - [`loader`]: when a load shows a loader, which one, and when it is wiped away.

pub mod auto_lod;
pub mod compose;
pub mod files;
pub mod image;
pub mod load;
pub mod loader;
pub mod lookup;
pub mod playback;
pub mod raw_anim;
pub mod reuse;
pub mod setup;
pub mod stats_log;
pub mod weapons;
