//! An asset's extension values as its manifest's `export` writes them, for the clipboard (C# `ExtensionExporter`,
//! AP-EXT-16). `ini-section`: the header (`{asset}` is the asset's name), then `key = value` per key that has a value,
//! the asset's own or inherited (what a tool that follows parents reads, so a hand copy matches it), in the form's order,
//! a record list as its numbered keys 1..N in row order. Keys with only a default are left out, and so is the
//! extension's switch. Values are raw. Every line ends with CRLF, the last one too.

use ap_gdf::ci::eq_ignore_case;

use crate::manifest::{Export, Item, RecordList, Section};
use crate::records;

/// `value_of`: a flat key's value, own else inherited (`None` when only its default applies). `rows_of`: a list's rows
/// joined, own else inherited (`None` for none).
pub fn write(
    export: &Export,
    asset: &str,
    sections: &[Section],
    enabled_by: Option<&str>,
    value_of: &dyn Fn(&str) -> Option<String>,
    rows_of: &dyn Fn(&RecordList) -> Option<String>,
) -> String {
    let mut out = String::new();
    out.push_str(&export.header.replace("{asset}", asset));
    out.push_str("\r\n");
    for section in sections {
        for item in section.items() {
            match item {
                Item::Field(f) => {
                    if enabled_by.is_some_and(|e| eq_ignore_case(e, &f.def.key)) {
                        continue;
                    }
                    if let Some(v) = value_of(&f.def.key).filter(|v| !v.is_empty()) {
                        out.push_str(&format!("{} = {v}\r\n", f.def.key));
                    }
                }
                Item::List(list) => {
                    if let Some(rows) = rows_of(list) {
                        for (i, r) in records::split(&rows).iter().enumerate() {
                            out.push_str(&format!("{} = {r}\r\n", list.key_of(i + 1)));
                        }
                    }
                }
            }
        }
    }
    out
}

/// How many values an export text holds (its lines but the header), for "Copied …: 3 values".
pub fn value_count(text: &str) -> usize {
    text.split("\r\n").filter(|l| !l.is_empty()).count().saturating_sub(1)
}

/// The status line after the export was copied (C# `MainViewModel.CopyExtensionExport`).
pub fn copied_status(export: &Export, title: &str, asset: &str, text: &str) -> String {
    let header = export.header.replace("{asset}", asset);
    match value_count(text) {
        0 => format!("Copied {header}: {asset} has no {title} values to copy yet."),
        1 => format!("Copied {header}: 1 value, its own and the ones it inherits."),
        n => format!("Copied {header}: {n} values, its own and the ones it inherits."),
    }
}

/// The export button's tooltip on the extension's first header.
pub fn export_tip(export: &Export, asset: &str) -> String {
    format!("Copies {asset}'s values as {}: its own and the ones it inherits.", export.header.replace("{asset}", asset))
}
