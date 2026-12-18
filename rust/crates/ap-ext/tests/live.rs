//! The real thing, read only: weapon-tech's own manifest and preview module (from its kit, copied to a temp folder)
//! and the BO3 install its consumer probes. Returns at once unless `APEX_TEST_BO3` is set (to the install root, or to
//! anything to use the default). Nothing under the install or the kit is written; the module loads from the copy.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test fails by panicking")]
#![allow(clippy::print_stdout, reason = "the live test reports what it found")]

use std::path::{Path, PathBuf};

use ap_ext::consumer::{ConsumerProbe, ConsumerState};
use ap_ext::loader;
use ap_ext::sim::{ConsentStore, SimulatorHost, SimulatorRequest, Status, WindowsDlls};

const DEFAULT_ROOT: &str = r"I:\SteamLibrary\steamapps\common\Call of Duty Black Ops III";
const KITS: &[&str] = &[r"K:\Github\weapon-tech\kit\apex", r"J:\Github\weapon-tech-sim\kit\apex"];

fn install() -> Option<PathBuf> {
    let v = std::env::var("APEX_TEST_BO3").ok()?;
    let p = PathBuf::from(&v);
    Some(if p.is_dir() { p } else { PathBuf::from(DEFAULT_ROOT) })
}

fn find_kit() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("APEX_TEST_WT_KIT") {
        let p = PathBuf::from(v);
        if p.join(loader::FILE_NAME).is_file() {
            return Some(p);
        }
    }
    KITS.iter().map(PathBuf::from).find(|p| p.join(loader::FILE_NAME).is_file())
}

#[test]
fn ap_ext_live_weapon_tech_loads_clean_and_its_module_runs() {
    let Some(root) = install() else { return };
    let Some(kit) = find_kit() else {
        println!("weapon-tech's kit isn't on this machine; nothing checked");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("weapon-tech");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(kit.join(loader::FILE_NAME), folder.join(loader::FILE_NAME)).unwrap();
    let built = kit.parent().and_then(Path::parent).map(|r| r.join(r"build\sim\weapon_tech_sim.dll"));
    let module = [Some(kit.join("weapon_tech_sim.dll")), built]
        .into_iter()
        .flatten()
        .find(|p| p.is_file());
    if let Some(m) = &module {
        std::fs::copy(m, folder.join("weapon_tech_sim.dll")).unwrap();
    }
    let loaded = loader::load_all(dir.path());
    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
    let wt = &loaded.manifests[0];
    assert!(wt.id == "weapon-tech" && wt.simulator.is_some());
    println!(
        "weapon-tech {}: {} sections, {} fields, {} tables",
        wt.version,
        wt.sections.len(),
        wt.fields().count(),
        wt.records().count()
    );

    // The consumer, read from the install as it is.
    if let Some(consumer) = &wt.consumer {
        let state = ConsumerProbe::new().evaluate(consumer, Some(&root));
        assert_ne!(state, ConsumerState::Unknown, "{} under {}", consumer.file, root.display());
        println!("consumer {} in {}: {state:?}", consumer.file, root.display());
    }

    let Some(_) = module else {
        println!("weapon_tech_sim.dll isn't built; the module wasn't checked");
        return;
    };
    let bytes = std::fs::read(folder.join("weapon_tech_sim.dll")).unwrap();
    assert_eq!(WindowsDlls::of_this_computer().problem(&bytes), None, "the module needs only Windows");
    let mut host = SimulatorHost::new(ConsentStore::new(None), None);
    let request = SimulatorRequest {
        extension: std::sync::Arc::new(wt.clone()),
        values: vec![
            ("wtEnabled".into(), "1".into()),
            ("wtSpringViewHip".into(), "30,1,1,4,2".into()),
            ("wtKick1".into(), "0,0,1,90,1,0.2,0.4,1".into()),
        ],
    };
    let result = host.create_blocking(&request, &mut |_| Some(true));
    assert_eq!(result.status, Status::Loaded, "{:?}", result.message);
    match result.simulation {
        Some(mut sim) => {
            let frame = sim.step(1.0 / 60.0, 0.0, 1);
            println!(
                "weapon_tech_sim stepped: ok {}, supported {:?}, note '{}'",
                frame.ok, frame.supported, frame.note
            );
        }
        None => println!("weapon_tech_sim declined the weapon: {:?}", result.message),
    }
    assert!(host.take_reports().is_empty());
    host.close();
}
