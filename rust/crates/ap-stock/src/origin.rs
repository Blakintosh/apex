//! What makes an asset record a stock asset: the engine type and name it has in the game's fastfiles and the zones that
//! define it, plus what has been read about it since it was opened (C# `StockOrigin`).

use crate::models::{StockDeps, StockDescription};
use crate::types;

#[derive(Debug, Clone, PartialEq)]
pub struct StockOrigin {
    pub engine_type: String,
    /// The name in the zone (a material keeps its techset folder: "mc/global_invisible").
    pub name: String,
    pub zones: Vec<String>,
    /// What `describe` read: the fields, the deffile they belong to, and what could not be read. None until read.
    pub description: Option<StockDescription>,
    /// The dependency closure behind the "Uses" list and the info line. None until read.
    pub deps: Option<StockDeps>,
    /// The dependency walk is running (the Uses list says so).
    pub deps_loading: bool,
    /// A note for when the walk won't run or failed.
    pub deps_note: String,
    /// Why reading it failed (shown in place of its fields); empty when it did not.
    pub problem: String,
    pub loading: bool,
}

impl StockOrigin {
    pub fn new(engine_type: impl Into<String>, name: impl Into<String>, zones: Vec<String>) -> Self {
        Self {
            engine_type: engine_type.into(),
            name: name.into(),
            zones,
            description: None,
            deps: None,
            deps_loading: false,
            deps_note: String::new(),
            problem: String::new(),
            loading: true,
        }
    }

    pub fn zone(&self) -> &str {
        self.zones.first().map_or("", String::as_str)
    }

    pub fn kind(&self) -> String {
        types::kind_of_engine(&self.engine_type)
    }
}
