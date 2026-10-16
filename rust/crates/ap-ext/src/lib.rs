//! Apex's schema extensions (C# `Services/Extensions`): an extension is a folder with a manifest that adds fields,
//! record tables and sections to asset types Apex already edits, and may ship one native module that drives the weapon
//! preview. Apex ships none; `docs/extensions.md` is the authors' reference.
//!
//! - [`loader`] reads manifests, tolerantly, saying what it left out ([`manifest`] is what it makes).
//! - [`registry`] merges them with each type's deffile schema.
//! - [`rule`] is `visibleWhen`; [`records`] and [`parts`] are the codecs for record tables and values in parts;
//!   [`table`] is a record table's edits and words; [`export`] and [`key_text`] are the export and the labels.
//! - [`asset`] is an asset's extensions over ap-model's store: values, inheritance, the switch, rules and the writes.
//! - [`consumer`] probes the install for the tool that reads the values.
//! - [`sim`] is the preview simulator: the host, its consent, and the recoil driver and spray trace.
//! - [`ffi`] holds every `unsafe` line (the module boundary), with its contract.
//!
//! Values live in the GDT's `.gdtx` sidecar, which `ap_model::sidecar` keeps and `ap_files` saves.

pub mod asset;
pub mod consumer;
pub mod export;
pub mod ffi;
pub mod json;
pub mod key_text;
pub mod loader;
pub mod manifest;
pub mod parts;
pub mod records;
pub mod registry;
pub mod rule;
pub mod sim;
pub mod table;
pub mod text;

pub use asset::AssetExtensions;
pub use manifest::{Diagnostic, Field, Item, Manifest, Problem, RecordList, Section};
pub use registry::{ExtensionSchema, Registry};
pub use rule::Rule;
