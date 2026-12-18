//! GDT files, pure. Everything here takes bytes and returns data; `ap-files` reads, watches and writes.
//!
//! The format is APE's: `"name" ( "type.gdf" )` or `"name" [ "parent" ]` headers over brace bodies of
//! `"key" "value"` pairs, values raw (a backslash is literal, a value ends at the next quote), `//` line comments,
//! in the machine's ANSI code page. See docs/rust/parity.md (AP-DATA, AP-SAVE).

pub mod encoding;
pub mod lex;
pub mod stamp;

pub mod derive;
pub mod index;
pub mod parse;

pub mod edits;
pub mod layout;
pub mod splice;
