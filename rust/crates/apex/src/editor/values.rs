//! Colour and file values as the GDTs spell them (AP-PROP-16, -17, -51, -56), pure.

use std::path::{Component, Path, PathBuf};

use ap_gdf::{PropertyDef, PropertyFileKind};

// ── Colours ────────────────────────────────────────────────────────────────────────────────────────────────────────

/// The value's four components as written: "0" fills a missing one, "1" a missing alpha.
pub fn color_parts(value: &str) -> [String; 4] {
    let mut parts = ["0".to_owned(), "0".to_owned(), "0".to_owned(), "1".to_owned()];
    for (i, p) in value.split(' ').filter(|p| !p.is_empty()).take(4).enumerate() {
        parts[i] = p.to_owned();
    }
    parts
}

/// A component as a number, clamped to 0–1 (one that isn't a number reads 0).
fn component_number(text: &str) -> f32 {
    ap_model::validate::parse_number(text).filter(|v| v.is_finite()).map_or(0., |v| v.clamp(0., 1.) as f32)
}

/// The colour as numbers for the swatch.
pub fn color_rgba(value: &str) -> [f32; 4] {
    let p = color_parts(value);
    [component_number(&p[0]), component_number(&p[1]), component_number(&p[2]), component_number(&p[3])]
}

/// A picker component as the GDTs write one: clamped to 0–1, at most six decimals, never an exponent.
fn component_text(value: f32) -> String {
    let v = (f64::from(value).clamp(0., 1.) * 1e6).round() / 1e6;
    let text = format!("{v:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-0" { "0".to_owned() } else { text.to_owned() }
}

/// `value` with component `index` replaced by `text`, every other character as written; a value too short for the
/// index is padded with the components [`color_parts`] would show.
pub fn with_component(value: &str, index: usize, text: &str) -> String {
    let mut found = 0;
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b' ' {
            i += 1;
            continue;
        }
        let end = value[i..].find(' ').map_or(value.len(), |e| i + e);
        if found == index {
            return format!("{}{text}{}", &value[..i], &value[end..]);
        }
        found += 1;
        i = end;
    }
    let parts = color_parts(value);
    let mut padded = value.trim_end().to_owned();
    for (k, part) in parts.iter().enumerate().take(index + 1).skip(found) {
        if !padded.is_empty() {
            padded.push(' ');
        }
        padded.push_str(if k == index { text } else { part });
    }
    padded
}

/// What the picker writes for `rgba` over `value` (AP-PROP-56): only the components that moved by at least 0.5e-6
/// are rewritten, so the others keep their exact text. `alpha`: the field shows alpha. The same colour gives `value`.
pub fn color_write(value: &str, rgba: [f32; 4], alpha: bool) -> String {
    let current = color_rgba(value);
    let mut out = value.to_owned();
    for i in 0..if alpha { 4 } else { 3 } {
        if (f64::from(current[i]) - f64::from(rgba[i]).clamp(0., 1.)).abs() >= 0.5e-6 {
            out = with_component(&out, i, &component_text(rgba[i]));
        }
    }
    out
}

// ── Files ──────────────────────────────────────────────────────────────────────────────────────────────────────────

/// The field's folder as modders name it ("model_export"); "the BO3 folder" for none.
pub fn root_name(def: &PropertyDef) -> String {
    let relative = def.relative_root.trim().replace('/', "\\");
    let relative = relative.trim_matches('\\');
    if relative.is_empty() { "the BO3 folder".to_owned() } else { relative.to_owned() }
}

/// The folder a file field's values are relative to: the install, then the field's own folder.
pub fn root_dir(install: &Path, def: &PropertyDef) -> PathBuf {
    let relative = def.relative_root.trim().replace('/', "\\");
    let relative = relative.trim_matches('\\');
    if relative.is_empty() { install.to_path_buf() } else { install.join(relative) }
}

/// `path` with `.` and `..` resolved, as `Path.GetFullPath` does without touching the disk.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// What a file picked for `def` is written as (AP-PROP-17): its path relative to the field's folder with its
/// backslashes escaped (`weapons\\ar\\gun.xmodel_bin`). A file outside the folder is refused with one line, except an
/// image, which is stored absolute as APE does.
pub fn file_value(install: &Path, def: &PropertyDef, picked: &Path) -> Result<String, String> {
    let dir = lexical(&root_dir(install, def));
    let full = lexical(picked);
    let lower = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
    let (dir_s, full_s) = (lower(&dir), lower(&full));
    let prefix = format!("{}\\", dir_s.trim_end_matches('\\'));
    let escape = |s: &str| s.replace('/', "\\").replace('\\', "\\\\");
    if full_s.starts_with(&prefix) {
        let original = full.to_string_lossy().replace('/', "\\");
        return Ok(escape(&original[prefix.len()..]));
    }
    if def.file_kind == PropertyFileKind::Texture {
        return Ok(escape(&full.to_string_lossy()));
    }
    let name =
        full.file_name().map_or_else(|| full.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
    Err(format!("{name} isn't inside {}. Pick a file in that folder.", root_name(def)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prop_51_colour_components_read_with_defaults() {
        assert_eq!(color_parts("0.5 1"), ["0.5", "1", "0", "1"]);
        assert_eq!(color_rgba("2 x 0.25"), [1., 0., 0.25, 1.]);
        assert_eq!(color_rgba(""), [0., 0., 0., 1.]);
    }

    #[test]
    fn ap_prop_56_the_picker_rewrites_only_what_moved() {
        assert_eq!(color_write("1 0.50 0 1", [1., 0.25, 0., 1.], true), "1 0.25 0 1");
        // The same colour keeps every component as written.
        assert_eq!(color_write("1  0.50 0", [1., 0.5, 0., 1.], true), "1  0.50 0");
        // A short value is padded.
        assert_eq!(color_write("1", [1., 0., 0.333_333_34, 1.], true), "1 0 0.333333");
        assert_eq!(color_write("0 0 0", [0., 0., 0., 0.5], true), "0 0 0 0.5");
        assert_eq!(color_write("0 0 0", [0., 0., 0., 0.5], false), "0 0 0");
    }

    #[test]
    fn ap_prop_17_a_picked_file_is_written_relative_to_its_folder() {
        let mut def = PropertyDef::new("model", "Model", "General", ap_gdf::PropertyKind::Text, "");
        def.relative_root = "model_export/".into();
        def.file_kind = PropertyFileKind::Model;
        let install = Path::new("C:\\BO3");
        assert_eq!(
            file_value(install, &def, Path::new("C:\\BO3\\model_export\\weapons\\ar\\gun.xmodel_bin")).as_deref(),
            Ok("weapons\\\\ar\\\\gun.xmodel_bin")
        );
        assert_eq!(
            file_value(install, &def, Path::new("c:\\bo3\\Model_Export\\x.xmodel_bin")).as_deref(),
            Ok("x.xmodel_bin")
        );
        assert_eq!(
            file_value(install, &def, Path::new("D:\\elsewhere\\gun.xmodel_bin")),
            Err("gun.xmodel_bin isn't inside model_export. Pick a file in that folder.".to_owned())
        );
        def.file_kind = PropertyFileKind::Texture;
        assert_eq!(file_value(install, &def, Path::new("D:\\art\\a.tif")).as_deref(), Ok("D:\\\\art\\\\a.tif"));
        def.relative_root.clear();
        assert_eq!(root_name(&def), "the BO3 folder");
    }
}
