//! The two spellings of an asset's type: the engine's (`stock.db`: XMODEL, ATTACHMENT_UNIQUE, XANIMPARTS) and the
//! GDT's (`xmodel`, `attachmentunique`, `xanim`, or one of the weapon deffiles). A *kind* is the spelling both sides
//! can be compared in: lower case, no underscores, every weapon deffile "weapon" (C# `StockTypes`).

/// Embedded LOD meshes: part of their model, never an asset anyone browses (about a third of the index).
pub const HIDDEN_ENGINE_TYPE: &str = "XMODELMESH";

/// The kind of an engine type: `XANIMPARTS` is "xanim", `ATTACHMENT_UNIQUE` "attachmentunique".
pub fn kind_of_engine(engine_type: &str) -> String {
    let kind = engine_type.replace('_', "").to_lowercase();
    if kind == "xanimparts" { "xanim".to_owned() } else { kind }
}

/// The kind of a GDT type: every weapon deffile is "weapon", the rest are their own names.
pub fn kind_of_apex(apex_type: &str) -> String {
    let kind = apex_type.replace('_', "").to_lowercase();
    if kind.ends_with("weapon") { "weapon".to_owned() } else { kind }
}

/// The type a stock row is shown as: the kind. Once a record's fields are read the weapon deffile ("bulletweapon")
/// takes its place, which is what the schema is looked up by.
pub fn display_type(engine_type: &str) -> String {
    kind_of_engine(engine_type)
}

/// A name as a GDT writes it. A stock material is listed under its techset folder ("mc/global_invisible"); the GDT,
/// and every reference to it, leaves the folder off.
pub fn bare_name<'a>(engine_type: &str, name: &'a str) -> &'a str {
    if !engine_type.eq_ignore_ascii_case("MATERIAL") {
        return name;
    }
    match name.find('/') {
        Some(slash) if slash > 0 => &name[slash + 1..],
        _ => name,
    }
}

/// The engine types a GDT type can be (the kind compared both ways), over the engine types the index holds.
pub fn engine_types_of_kind<'a>(kind: &str, engine_types: &'a [String]) -> Vec<&'a str> {
    engine_types.iter().map(String::as_str).filter(|engine| kind_of_engine(engine) == kind).collect()
}

/// What an asset of this kind is called in a sentence ("weapon", "model", "animation").
pub fn noun(kind: &str) -> &str {
    match kind {
        "xmodel" => "model",
        "xanim" => "animation",
        "fx" => "effect",
        "attachmentunique" => "attachment",
        other => other,
    }
}

/// A DXGI format number as the shipped image names it (BC1, BC7, ...); the number when unknown.
///
/// 0.4.4 labelled 82 (`BC5_TYPELESS`) "BC4" because its table ran the two block formats together. The families are
/// 79–81 BC4 and 82–84 BC5 (`ap_lib_fix_bc5_typeless_is_bc5`).
pub fn dxgi_format_name(dxgi: i32) -> String {
    match dxgi {
        70..=72 => "BC1".to_owned(),
        73..=75 => "BC2".to_owned(),
        76..=78 => "BC3".to_owned(),
        79..=81 => "BC4".to_owned(),
        82..=84 => "BC5".to_owned(),
        94..=96 => "BC6H".to_owned(),
        97..=99 => "BC7".to_owned(),
        28 | 29 => "RGBA8".to_owned(),
        61 => "R8".to_owned(),
        0 => String::new(),
        other => format!("DXGI {other}"),
    }
}

/// The file name the helper gives a manifest: characters Windows file names can't hold become `_`.
pub fn manifest_file_name(name: &str) -> String {
    name.chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c })
        .collect()
}

/// A count with thousands separators, as .NET's `N0` writes it in the invariant culture ("1,203").
pub(crate) fn n0(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
