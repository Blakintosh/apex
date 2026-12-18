//! Apex's asset model, pure. The app holds one `store::AssetStore` per install; views read it and send it edits.
//! Nothing here touches the disk: `ap-files` loads bytes and writes the save plan this crate builds.

// Records, edits, undo, placement and the save plan.
pub mod history;
pub mod placement;
pub mod plan;
pub mod record;
pub mod sidecar;
pub mod store;

// Search, validation and line lists, over the store's records.
pub mod chips;
pub mod lines;
pub mod query;
pub mod validate;
pub mod view;
pub mod refjob;

// App services that need no disk: asset links, the weapon class change, and the Matrix view's grid detection.
pub mod key_grid;
pub mod link;
pub mod weapon_class;
