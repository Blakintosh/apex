//! Reading and writing `ui.json`'s text the way 0.4.4 does: System.Text.Json with `WriteIndented = true` on Windows
//! (two-space indent, CRLF, no trailing newline) and its default encoder, which writes `+ < > & ' " `` ` `` and
//! everything outside ASCII as `\uXXXX`. Blackbird's `bb-settings` writes `settings.json` the same way.

use std::io::{self, Write};

use serde::Serialize;
use serde_json::Value;
use serde_json::ser::{CharEscape, Formatter, Serializer};

use super::model::{SCHEMA_VERSION, UiSettings};

/// Why `ui.json` couldn't be read. Each one is "damaged" to the store.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    /// Empty or only whitespace.
    #[error("the settings file is empty")]
    Empty,
    /// The JSON literal `null`.
    #[error("the settings file holds null")]
    Null,
    /// Not valid JSON, not an object, or a value of the wrong type.
    #[error("the settings file isn't valid: {0}")]
    Invalid(String),
}

/// Reads `ui.json`, applying 0.4.4's defaults for missing keys. A UTF-8 byte order mark is ignored, as
/// `File.ReadAllText` ignores it. A known key holding `null` counts as missing (0.4.4 left a null list or string in
/// the model and failed on it later). Keys this version doesn't know are kept.
pub fn parse(json: &str) -> Result<UiSettings, ParseError> {
    let json = json.strip_prefix('\u{feff}').unwrap_or(json);
    if json.trim().is_empty() {
        return Err(ParseError::Empty);
    }
    let mut value: Value = serde_json::from_str(json).map_err(|e| ParseError::Invalid(e.to_string()))?;
    let invalid = |e: serde_json::Error| ParseError::Invalid(e.to_string());
    match &mut value {
        Value::Null => Err(ParseError::Null),
        Value::Object(object) => {
            let known = match serde_json::to_value(UiSettings::default()) {
                Ok(Value::Object(known)) => known,
                _ => serde_json::Map::new(),
            };
            // A key whose default is not null is not an `Option`: a null there is read as missing.
            let nulled = |key: &String, v: &Value| v.is_null() && known.get(key).is_some_and(|d| !d.is_null());
            if object.iter().any(|(key, v)| nulled(key, v)) {
                object.retain(|key, v| !nulled(key, v));
                return serde_json::from_value(value).map_err(invalid);
            }
            // Read from the text, not the parsed value: a parsed object sorts its keys, and `DockHeights` keeps the
            // order they were first set in.
            serde_json::from_str(json).map_err(invalid)
        }
        _ => serde_json::from_str(json).map_err(invalid),
    }
}

/// Writes `ui.json` as 0.4.4 writes it for the keys it knows, plus `SchemaVersion` (at least [`SCHEMA_VERSION`]) and
/// any key this version kept from a newer file.
#[must_use]
pub fn to_json(settings: &UiSettings) -> String {
    let versioned;
    let settings = if settings.schema_version < SCHEMA_VERSION {
        versioned = UiSettings { schema_version: SCHEMA_VERSION, ..settings.clone() };
        &versioned
    } else {
        settings
    };
    let mut out = Vec::with_capacity(4096);
    let mut serializer = Serializer::with_formatter(&mut out, CsFormatter::default());
    // Plain data into memory: a failure would mean a map key that isn't a string, which this model doesn't have.
    if settings.serialize(&mut serializer).is_err() {
        return String::new();
    }
    String::from_utf8(out).unwrap_or_default()
}

/// System.Text.Json's indented layout and default escaping.
#[derive(Default)]
struct CsFormatter {
    depth: usize,
    has_value: bool,
}

impl CsFormatter {
    fn newline_indent<W: ?Sized + Write>(&self, writer: &mut W) -> io::Result<()> {
        writer.write_all(b"\r\n")?;
        for _ in 0..self.depth {
            writer.write_all(b"  ")?;
        }
        Ok(())
    }

    fn begin<W: ?Sized + Write>(&mut self, writer: &mut W, open: &[u8]) -> io::Result<()> {
        self.depth += 1;
        self.has_value = false;
        writer.write_all(open)
    }

    fn end<W: ?Sized + Write>(&mut self, writer: &mut W, close: &[u8]) -> io::Result<()> {
        self.depth -= 1;
        if self.has_value {
            self.newline_indent(writer)?;
        }
        writer.write_all(close)
    }

    fn begin_item<W: ?Sized + Write>(&self, writer: &mut W, first: bool) -> io::Result<()> {
        if !first {
            writer.write_all(b",")?;
        }
        self.newline_indent(writer)
    }
}

/// How the default `JavaScriptEncoder` writes a character, or `None` when it is written as is.
fn cs_escape(c: char) -> Option<String> {
    match c {
        '\n' => Some("\\n".into()),
        '\r' => Some("\\r".into()),
        '\t' => Some("\\t".into()),
        '\u{8}' => Some("\\b".into()),
        '\u{c}' => Some("\\f".into()),
        '\\' => Some("\\\\".into()),
        '"' | '&' | '\'' | '+' | '<' | '>' | '`' => Some(format!("\\u{:04X}", u32::from(c))),
        ' '..='~' => None,
        _ => {
            let mut units = [0_u16; 2];
            Some(c.encode_utf16(&mut units).iter().map(|unit| format!("\\u{unit:04X}")).collect())
        }
    }
}

impl Formatter for CsFormatter {
    fn write_f64<W: ?Sized + Write>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        // .NET writes the shortest text that round-trips, as Rust's `Display` does: `248` for 248.0, `0.5` for 0.5.
        // Only the exponent form differs, and sizes in the file are never that large.
        write!(writer, "{value}")
    }

    fn write_string_fragment<W: ?Sized + Write>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()> {
        let mut start = 0;
        for (at, c) in fragment.char_indices() {
            if let Some(escaped) = cs_escape(c) {
                writer.write_all(&fragment.as_bytes()[start..at])?;
                writer.write_all(escaped.as_bytes())?;
                start = at + c.len_utf8();
            }
        }
        writer.write_all(&fragment.as_bytes()[start..])
    }

    fn write_char_escape<W: ?Sized + Write>(&mut self, writer: &mut W, escape: CharEscape) -> io::Result<()> {
        let byte = match escape {
            CharEscape::Quote => b'"',
            CharEscape::ReverseSolidus => b'\\',
            CharEscape::Solidus => b'/',
            CharEscape::Backspace => 0x08,
            CharEscape::FormFeed => 0x0c,
            CharEscape::LineFeed => b'\n',
            CharEscape::CarriageReturn => b'\r',
            CharEscape::Tab => b'\t',
            CharEscape::AsciiControl(byte) => byte,
        };
        match cs_escape(char::from(byte)) {
            Some(escaped) => writer.write_all(escaped.as_bytes()),
            None => writer.write_all(&[byte]),
        }
    }

    fn begin_array<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.begin(writer, b"[")
    }

    fn end_array<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.end(writer, b"]")
    }

    fn begin_array_value<W: ?Sized + Write>(&mut self, writer: &mut W, first: bool) -> io::Result<()> {
        self.begin_item(writer, first)
    }

    fn end_array_value<W: ?Sized + Write>(&mut self, _writer: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }

    fn begin_object<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.begin(writer, b"{")
    }

    fn end_object<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.end(writer, b"}")
    }

    fn begin_object_key<W: ?Sized + Write>(&mut self, writer: &mut W, first: bool) -> io::Result<()> {
        self.begin_item(writer, first)
    }

    fn begin_object_value<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        writer.write_all(b": ")
    }

    fn end_object_value<W: ?Sized + Write>(&mut self, _writer: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
}
