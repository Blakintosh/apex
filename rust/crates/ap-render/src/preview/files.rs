//! GDT path values to files on disk (C# `PreviewFileResolver`): a value is tried under a root as given, then with
//! each candidate extension substituted for its own and appended to it. Windows matches case on its own. Blocking IO:
//! call off the UI thread.

use std::path::{Path, PathBuf};

/// The extensions a model file value may name.
pub const MODEL_EXTENSIONS: [&str; 2] = [".xmodel_bin", ".xmodel_export"];
/// The extensions an anim file value may name.
pub const ANIM_EXTENSIONS: [&str; 2] = [".xanim_bin", ".xanim_export"];

/// Trims quotes and whitespace, and makes every separator (escaped `\\`, `/`) one backslash.
pub fn normalize(raw: &str) -> String {
    let s = raw.trim().trim_matches('"');
    s.replace("\\\\", "\\").replace('/', "\\")
}

fn probe(absolute: &Path, extensions: &[&str]) -> Option<PathBuf> {
    if absolute.is_file() {
        return Some(std::path::absolute(absolute).unwrap_or_else(|_| absolute.to_path_buf()));
    }
    let text = absolute.to_string_lossy();
    let without_ext = match (text.rfind('.'), text.rfind('\\')) {
        (Some(dot), Some(sep)) if dot > sep => &text[..dot],
        (Some(dot), None) => &text[..dot],
        _ => &text[..],
    };
    for ext in extensions {
        let ext = if ext.starts_with('.') { (*ext).to_owned() } else { format!(".{ext}") };
        for candidate in [format!("{without_ext}{ext}"), format!("{text}{ext}")] {
            let p = PathBuf::from(candidate);
            if p.is_file() {
                return Some(std::path::absolute(&p).unwrap_or(p));
            }
        }
    }
    None
}

/// `raw` under `root` (or on its own when absolute), probing `extensions`; `None` when nothing exists.
pub fn resolve_relative(root: &Path, raw: &str, extensions: &[&str]) -> Option<PathBuf> {
    let norm = normalize(raw);
    if norm.is_empty() {
        return None;
    }
    let p = Path::new(&norm);
    if p.is_absolute() {
        return probe(p, extensions);
    }
    probe(&root.join(norm.trim_start_matches('\\')), extensions)
}

/// A file value under `primary` (`model_export`, `xanim_export`), else under the install root.
pub fn resolve_file(install_root: &Path, primary: &Path, raw: &str, extensions: &[&str]) -> Option<PathBuf> {
    resolve_relative(primary, raw, extensions).or_else(|| resolve_relative(install_root, raw, extensions))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prev_19_values_resolve_with_their_extension_substituted_or_appended() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::create_dir_all(dir.path().join("model_export").join("w")).expect("dirs");
        std::fs::write(dir.path().join("model_export").join("w").join("gun.xmodel_bin"), b"x").expect("write");
        let me = dir.path().join("model_export");
        assert!(resolve_file(dir.path(), &me, "w\\\\gun.XMODEL_BIN", &MODEL_EXTENSIONS).is_some());
        assert!(resolve_file(dir.path(), &me, "w/gun", &MODEL_EXTENSIONS).is_some());
        assert!(resolve_file(dir.path(), &me, "w\\gun.xmodel_export", &MODEL_EXTENSIONS).is_some());
        assert!(resolve_file(dir.path(), &me, "model_export\\w\\gun.xmodel_bin", &MODEL_EXTENSIONS).is_some());
        assert!(resolve_file(dir.path(), &me, "w\\other.xmodel_bin", &MODEL_EXTENSIONS).is_none());
        assert!(resolve_file(dir.path(), &me, " ", &MODEL_EXTENSIONS).is_none());
    }
}
