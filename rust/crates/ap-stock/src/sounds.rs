//! The stock sound aliases (AP-SND): what a list is asked for, what the helper's `sounds`, `sound` and `sound_export`
//! answer (C# `StockSounds`).

use serde_json::Value;

use crate::json::{array, boolean, int, long, str, strings};

/// What a stock sound list is asked for (the helper's `sounds`; docs/protocol.md).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockSoundQuery {
    pub query: String,
    pub zone: Option<String>,
    pub lang: Option<String>,
    pub status: Option<String>,
    /// One item per alias name and language (true), or one per definition (false).
    pub group: bool,
    pub limit: usize,
    pub offset: usize,
}

impl Default for StockSoundQuery {
    fn default() -> Self {
        Self { query: String::new(), zone: None, lang: None, status: None, group: true, limit: 200, offset: 0 }
    }
}

/// One definition of a sound alias in one zone's bank (the helper's ungrouped item, and a grouped item's best one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockSoundDef {
    pub name: String,
    pub zone: String,
    pub bank: String,
    pub lang: String,
    pub hash: String,
    pub variants: i32,
    /// "loaded", "streamed", "primed" or "unknown".
    pub storage: String,
    pub looping: bool,
    pub file: String,
    /// "ok", "no_file", "no_audio" or "unreadable": whether the reader found the audio.
    pub status: String,
    pub bank_file: String,
    pub duration_ms: i32,
    pub channels: i32,
    pub rate: i32,
    /// "flac", "pcm16" or "other": how the bank stores the audio.
    pub format: String,
    pub size: i64,
    pub secondary: bool,
    pub stop: bool,
    pub duck: bool,
    pub facial: bool,
}

impl StockSoundDef {
    pub fn has_audio(&self) -> bool {
        self.status == "ok"
    }

    pub fn parse(e: &Value) -> Self {
        Self {
            name: str(e, "name"),
            zone: str(e, "zone"),
            bank: str(e, "bank"),
            lang: or(str(e, "lang"), "all"),
            hash: str(e, "hash"),
            variants: int(e, "variants"),
            storage: or(str(e, "storage"), "unknown"),
            looping: boolean(e, "looping"),
            file: str(e, "file"),
            status: str(e, "status"),
            bank_file: str(e, "bank_file"),
            duration_ms: int(e, "duration_ms"),
            channels: int(e, "channels"),
            rate: int(e, "rate"),
            format: str(e, "format"),
            size: long(e, "size"),
            secondary: boolean(e, "secondary"),
            stop: boolean(e, "stop"),
            duck: boolean(e, "duck"),
            facial: boolean(e, "facial"),
        }
    }
}

fn or(text: String, fallback: &str) -> String {
    if text.is_empty() { fallback.to_owned() } else { text }
}

/// One row of the stock sound list: an alias name in a language (grouped), or one definition (ungrouped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockSoundItem {
    pub name: String,
    pub lang: String,
    pub hash: String,
    pub definitions: i32,
    pub zones: Vec<String>,
    pub variants: i32,
    pub looping: bool,
    pub storage: String,
    pub duration_ms: i32,
    pub channels: i32,
    pub rate: i32,
    pub has_audio: bool,
}

impl StockSoundItem {
    pub fn zone(&self) -> &str {
        self.zones.first().map_or("", String::as_str)
    }

    pub fn parse(e: &Value) -> Self {
        let mut zones = strings(e, "zones");
        if zones.is_empty() {
            let one = str(e, "zone");
            if !one.is_empty() {
                zones = vec![one];
            }
        }
        let has_audio = match e.get("has_audio") {
            Some(h) => h == &Value::Bool(true),
            None => str(e, "status") == "ok",
        };
        Self {
            name: str(e, "name"),
            lang: or(str(e, "lang"), "all"),
            hash: str(e, "hash"),
            definitions: int(e, "definitions").max(1),
            zones,
            variants: int(e, "variants"),
            looping: boolean(e, "looping"),
            storage: or(str(e, "storage"), "unknown"),
            duration_ms: int(e, "duration_ms"),
            channels: int(e, "channels"),
            rate: int(e, "rate"),
            has_audio,
        }
    }
}

/// A page of the sound list: `total` counts every match, before limit and offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockSoundPage {
    pub total: i32,
    pub items: Vec<StockSoundItem>,
}

impl StockSoundPage {
    pub fn parse(e: &Value) -> Self {
        Self { total: int(e, "total"), items: array(e, "items").iter().map(StockSoundItem::parse).collect() }
    }
}

/// Every definition of one alias name (the helper's `sound`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockSoundDefs {
    pub name: String,
    pub definitions: Vec<StockSoundDef>,
}

impl StockSoundDefs {
    pub fn parse(e: &Value) -> Self {
        Self { name: str(e, "name"), definitions: array(e, "definitions").iter().map(StockSoundDef::parse).collect() }
    }
}

/// What `sound_export` wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockSoundExport {
    pub path: String,
    pub format: String,
    pub zone: String,
    pub bank: String,
    pub file: String,
    pub variant: i32,
    pub variants: i32,
    pub bytes: i64,
    pub duration_ms: i32,
    pub channels: i32,
    pub rate: i32,
}

impl StockSoundExport {
    pub fn parse(e: &Value) -> Self {
        Self {
            path: str(e, "path"),
            format: str(e, "format"),
            zone: str(e, "zone"),
            bank: str(e, "bank"),
            file: str(e, "file"),
            variant: int(e, "variant"),
            variants: int(e, "variants"),
            bytes: long(e, "bytes"),
            duration_ms: int(e, "duration_ms"),
            channels: int(e, "channels"),
            rate: int(e, "rate"),
        }
    }
}
