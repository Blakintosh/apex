//! BO3 deffiles (`.awi` and the `.h` files they include), pure: the lexer, parser and interpreter for their
//! AngelScript subset, the recording host their `GenerateUI` runs against, the schema mapping that turns a run into
//! the property editor's schema, per-asset rules (overlays), deffile buttons, and the scraped field defaults.
//!
//! Files come in through [`loader::Source`] and techsetdefs through [`techset::TechsetdefLibrary`]; nothing here
//! reads the disk, the environment or a clock.
//!
//! Port of `Apex.Editor/Services/Gdf/*`, `Apex.Editor/Models/Schema.cs` and `SchemaRegistry.cs`, and
//! `Apex.Render.Data/Gdt/DeffileDefaults.cs`.

pub mod ast;
pub mod buttons;
pub mod ci;
pub mod defaults;
pub mod interp;
pub mod lex;
pub mod loader;
pub mod mapper;
pub mod mock;
pub mod num;
pub mod parse;
pub mod purity;
pub mod record;
pub mod runtime;
pub mod schema;
pub mod techset;
pub mod text;
pub mod value;

pub use ci::{CiMap, CiSet};
pub use loader::{Loaded, Source, load_all};
pub use runtime::{GdfRuntime, PropertyRule, SchemaOverlay};
pub use schema::{AssetSchema, PropertyDef, PropertyFileKind, PropertyKind, PropertyTextEditor};
