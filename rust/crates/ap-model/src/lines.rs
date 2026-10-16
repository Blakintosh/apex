//! Line lists (C# `Services/LineList.cs`): the deffile's Text entries ("one per line"), whose lines are separated by
//! the literal text `\r\n` as APE's multi-line box writes them into the GDT (values are raw; the backslashes are
//! characters, not a newline).
//!
//! Writing back keeps the value's own shape. Blank lines aren't items, so an edit drops blank lines between items, but
//! the run of separators after the last item is kept exactly: 96% of skinOverride values and every materials value end
//! in one separator, and 82 hideTags values carry 32 of them (padding left over from the fixed 32-line tag list older
//! tools wrote; blank names hide nothing). Keeping the run means an edited value differs from the original only in the
//! items the user touched. A value that starts empty takes the style most of the install uses for that field: a
//! closing separator for skinOverride and materials, none for the rest.

use ap_gdf::PropertyDef;
use ap_gdf::ci::eq_ignore_case;

use crate::validate::Lookup;

/// What one line of a line-list field holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineShape {
    /// Free text (comments, mods, bone controllers).
    Plain,
    /// A material name (xmodel `materials`).
    Material,
    /// "surfaceMaterial replacement" (xmodel `skinOverride`); the replacement may be `nodraw`.
    SkinOverride,
    /// A bone (tag) of the asset's model (weapon `hideTags`).
    Bone,
}

/// The text between two lines of a value: a backslash, `r`, a backslash, `n`.
pub const SEPARATOR: &str = r"\r\n";

/// The replacement that hides a surface rather than naming a material.
pub const NO_DRAW: &str = "nodraw";

/// The shape of a field's lines, by its key (then by whether it names the model whose bones it offers).
pub fn shape_of(def: &PropertyDef) -> LineShape {
    if eq_ignore_case(&def.key, "materials") {
        LineShape::Material
    } else if eq_ignore_case(&def.key, "skinOverride") {
        LineShape::SkinOverride
    } else if !def.model_keys.is_empty() {
        LineShape::Bone
    } else {
        LineShape::Plain
    }
}

/// The value's items: its non-blank lines, each exactly as written.
pub fn items(value: &str) -> Vec<&str> {
    value.split(SEPARATOR).filter(|line| !line.trim().is_empty()).collect()
}

/// How many separators close the value (all of them, for a value that is only blank lines).
pub fn trailing_separators(value: &str) -> usize {
    let mut count = 0;
    let mut rest = value;
    while let Some(head) = rest.strip_suffix(SEPARATOR) {
        count += 1;
        rest = head;
    }
    count
}

/// `items` written in the shape of `previous` (the value they replace): joined by the separator and closed by the same
/// run of separators. With no items left, only a padded value (two or more separators) keeps its padding; anything
/// else becomes empty.
pub fn compose<S: AsRef<str>>(items: &[S], previous: &str, shape: LineShape) -> String {
    let trailing = if previous.is_empty() {
        usize::from(matches!(shape, LineShape::Material | LineShape::SkinOverride))
    } else {
        trailing_separators(previous)
    };
    if items.is_empty() {
        return if trailing >= 2 { SEPARATOR.repeat(trailing) } else { String::new() };
    }
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(SEPARATOR);
        }
        out.push_str(item.as_ref());
    }
    out.push_str(&SEPARATOR.repeat(trailing));
    out
}

/// A skinOverride line split into its surface material and its replacement (either may be empty), at the first space
/// or tab.
pub fn split_pair(line: &str) -> (&str, &str) {
    let trimmed = line.trim();
    match trimmed.find([' ', '\t']) {
        None => (trimmed, ""),
        Some(at) => (&trimmed[..at], trimmed[at + 1..].trim()),
    }
}

/// A pair as its line.
pub fn join_pair(surface: &str, replacement: &str) -> String {
    if replacement.is_empty() {
        surface.trim().to_owned()
    } else {
        format!("{} {}", surface.trim(), replacement.trim())
    }
}

/// The material a line references (for the warning mark): the line itself, or a skinOverride's replacement unless it
/// is `nodraw`.
pub fn material_of(line: &str, shape: LineShape) -> Option<&str> {
    match shape {
        LineShape::Material => Some(line.trim()),
        LineShape::SkinOverride => {
            let (_, replacement) = split_pair(line);
            (!replacement.is_empty() && !eq_ignore_case(replacement, NO_DRAW)).then_some(replacement)
        }
        _ => None,
    }
}

/// The field's problem: the materials its lines name that aren't in the index and don't ship with the game.
pub fn problem(def: &PropertyDef, value: &str, env: &dyn Lookup) -> Option<String> {
    let shape = shape_of(def);
    if !matches!(shape, LineShape::Material | LineShape::SkinOverride) || value.is_empty() {
        return None;
    }
    let missing: Vec<&str> = items(value)
        .into_iter()
        .filter_map(|line| material_of(line, shape))
        .filter(|name| !name.is_empty() && !env.asset_exists("material", name) && !env.shipped("material", name))
        .collect();
    match missing.as_slice() {
        [] => None,
        [one] => Some(format!("No material named ‘{one}’")),
        _ => Some(format!("{} materials not found: {}", missing.len(), missing.join(", "))),
    }
}

/// "3 tags": the one-line summary a table cell shows.
pub fn summary(shape: LineShape, count: usize) -> String {
    let (one, many) = match shape {
        LineShape::Material => ("material", "materials"),
        LineShape::SkinOverride => ("override", "overrides"),
        LineShape::Bone => ("tag", "tags"),
        LineShape::Plain => ("line", "lines"),
    };
    match count {
        0 => format!("No {many}"),
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}
