//! Reads a real install, read-only. Skipped unless `APEX_TEST_BO3` names the Black Ops III folder. Nothing is created,
//! changed or removed there.

#![allow(clippy::print_stdout)]

use std::collections::HashSet;
use std::sync::Arc;

use ap_files::{CheckResult, DetectInputs, FsProbe, GameEnvironment, Probe, check, enumerate_gdts, gdt_roots, locate};

#[test]
fn detects_the_install_and_lists_its_catalog() {
    let Ok(root) = std::env::var("APEX_TEST_BO3") else {
        return;
    };
    let probe: Arc<dyn Probe> = Arc::new(FsProbe);
    let inputs = DetectInputs { simulate_no_install: true, ..DetectInputs::default() };

    let checked = check(&root, &inputs, &probe);
    assert!(matches!(checked, CheckResult::Install(_)), "{root} is not an install: {checked:?}");
    let env = GameEnvironment::detect(&inputs, Some(&root), &probe);
    assert!(env.is_available());
    assert!(env.deffiles_dir().is_some_and(|d| d.is_dir()));
    assert!(locate(&format!(r"{root}\bin"), &inputs, &probe).is_ok());

    let roots = gdt_roots(&env);
    let found = enumerate_gdts(&env);
    let existing = roots.iter().filter(|r| r.is_dir()).count();
    let unique: HashSet<_> = found.iter().map(|s| s.full_path.to_string_lossy().to_lowercase()).collect();
    assert_eq!(unique.len(), found.len(), "each GDT once");
    assert!(found.iter().all(|s| !s.relative_name.contains('\\') && s.full_path.is_file()));
    assert!(roots[0].ends_with("source_data"));
    println!("LIVE root={}", env.bo3_root().map(|r| r.display().to_string()).unwrap_or_default());
    println!("LIVE folders={} existing={} gdt_files={}", roots.len(), existing, found.len());
    for r in &roots {
        let n = found.iter().filter(|s| s.full_path.starts_with(r)).count();
        println!("LIVE   {} -> {n}", r.display());
    }
}
