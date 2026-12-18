//! Ordered extension sources. Registry records only locate manifests, never authorize code.
use super::{Diagnostic, Loaded, Problem, eq_ignore_case, is_link, load_all, load_folders, resolve_in};
use std::path::{Path, PathBuf};

fn install_hash(root: &Path) -> String {
    let text = root.to_string_lossy();
    let path = match text.strip_prefix(r"\\?\UNC\") {
        Some(unc) => format!(r"\\{unc}"),
        None => text.trim_start_matches(r"\\?\").to_owned(),
    };
    let path = path.to_lowercase().replace('/', "\\");
    let hash = path
        .trim_end_matches('\\')
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}")
}

fn managed_folder(record: &Path, root: &Path) -> Option<PathBuf> {
    let data = std::fs::read_to_string(record).ok()?;
    let json: serde_json::Value = serde_json::from_str(data.trim_start_matches('\u{feff}')).ok()?;
    let install = Path::new(json.get("install")?.as_str()?);
    if !install.is_absolute() || std::fs::canonicalize(install).ok()? != root {
        return None;
    }
    let relative = json.pointer("/contributes/apex/extensionDir")?.as_str()?;
    let folder = resolve_in(root, relative)?;
    for parent in folder.ancestors().take_while(|p| *p != root) {
        if is_link(parent).ok()? {
            return None;
        }
    }
    Some(folder)
}

pub fn discover(root: &Path, override_dir: Option<&Path>, components: Option<&Path>, manual: Option<&Path>) -> Loaded {
    let mut out = override_dir.map(load_all).unwrap_or_default();
    let mut managed = Loaded::default();
    if let (Some(components), Ok(root)) = (components, std::fs::canonicalize(root)) {
        let dir = components.join(install_hash(&root));
        let mut records: Vec<_> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|s| s.eq_ignore_ascii_case("json")))
            .collect();
        records.sort();
        load_folders(records.iter().filter_map(|p| managed_folder(p, &root)).collect(), &mut managed, true);
    }
    for source in [managed, manual.map(load_all).unwrap_or_default()] {
        out.diagnostics.extend(source.diagnostics);
        for m in source.manifests {
            if let Some(first) = out.manifests.iter().find(|x| eq_ignore_case(&x.id, &m.id)) {
                out.diagnostics.push(Diagnostic {
                    extension: m.id,
                    problem: Problem::Disabled,
                    message: format!(
                        "{} is shadowed by {} (same extension ID).",
                        m.path.display(),
                        first.path.display()
                    ),
                });
            } else {
                out.manifests.push(m);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_shadows_managed_which_shadows_manual() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let dev = root.join("dev");
        let manual = root.join("manual");
        let components = root.join("BO3ModTools/components");
        let records = components.join(install_hash(&root));
        std::fs::create_dir_all(&records).unwrap();
        let record = serde_json::json!({"install":root,"contributes":{"apex":{"extensionDir":"bin/test/apex"}}});
        std::fs::write(records.join("test.json"), record.to_string()).unwrap();
        for (folder, version) in
            [(dev.join("test"), "3"), (root.join("bin/test/apex"), "2"), (manual.join("test"), "1")]
        {
            std::fs::create_dir_all(&folder).unwrap();
            let m = serde_json::json!({"apexSchema":1,"id":"test","version":version,"targets":["weapon"],
                "sections":[{"title":"Test","fields":[{"key":"custom","kind":"text"}]}]});
            std::fs::write(folder.join("extension.json"), m.to_string()).unwrap();
        }
        let loaded = discover(&root, Some(&dev), Some(&components), Some(&manual));
        assert_eq!(loaded.manifests.len(), 1, "{loaded:?}");
        assert_eq!(loaded.manifests[0].version, "3");
        assert_eq!(loaded.diagnostics.iter().filter(|d| d.message.contains("shadowed")).count(), 2);
        assert_eq!(discover(&root, None, Some(&components), Some(&manual)).manifests[0].version, "2");
        assert_eq!(install_hash(Path::new(r"\\?\C:\Games\BO3\")), install_hash(Path::new("c:/games/bo3")));
    }
}
