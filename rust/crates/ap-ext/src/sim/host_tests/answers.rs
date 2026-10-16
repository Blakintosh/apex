//! The module manifest member, consent, and its answers file.

#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used, reason = "a test fails by panicking")]

use super::*;

// ── The fixture ─────────────────────────────────────────────────────────────

#[test]
fn ap_ext_19_the_fixture_modules_are_the_build_of_their_sources() {
    let text = std::fs::read_to_string(built().join("hashes.txt")).unwrap();
    let recorded: Vec<(&str, &str)> = text.lines().filter_map(|l| l.split_once("  ")).map(|(h, n)| (n, h)).collect();
    let text_hash = |p: &Path| -> String {
        let t = std::fs::read_to_string(p).unwrap().replace("\r\n", "\n");
        Sha256::digest(t.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
    };
    let src = built().join("..");
    let header = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/plugin-abi/apex_sim.h");
    let mut stale = Vec::new();
    for (name, hash) in &recorded {
        let now = match *name {
            "apex_sim.h" => text_hash(&header),
            n if n.ends_with(".c") => text_hash(&src.join(n)),
            n => sha_of(&built().join(n)),
        };
        if now != *hash {
            stale.push(*name);
        }
    }
    assert_eq!(recorded.len(), 13);
    assert!(stale.is_empty(), "changed since the build: {stale:?}; run Apex.Shots\\Fixtures\\simulator\\build.ps1");
}

// ── The manifest ────────────────────────────────────────────────────────────

#[test]
fn ap_ext_18_a_module_inside_the_folder_is_accepted_and_nothing_loads() {
    let e = ext("sim-fixture.dll");
    let (m, d) = read(&e.folder);
    let m = m.unwrap();
    let s = m.simulator.as_ref().unwrap();
    assert_eq!(s.module, "sim-fixture.dll");
    assert_eq!(s.full_path, e.folder.join("sim-fixture.dll"));
    assert!(d.is_empty(), "{d:?}");
    assert_eq!(m.sections.len(), 1);
    assert!(!ffi::is_loaded(&s.full_path));
}

#[test]
fn ap_ext_18_refused_module_paths_leave_the_module_out_and_the_fields_in() {
    for module in
        [r"..\sim-fixture.dll", "sub/../../x.dll", r"C:\Windows\System32\kernel32.dll", "x.exe", "*.dll", "x.dll "]
    {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join(SIM_ID);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(FILE_NAME), sim_manifest(module, None)).unwrap();
        let (m, d) = read(&folder);
        let m = m.unwrap();
        assert!(m.simulator.is_none() && m.sections.len() == 1, "{module}");
        assert!(
            d.iter().any(|x| x.problem == Problem::Skipped && x.message.contains("preview module was left out")),
            "{module}: {d:?}"
        );
    }
}

#[test]
fn ap_ext_18_a_module_behind_a_junction_is_refused() {
    let e = ext("sim-fixture.dll");
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::copy(built().join("sim-fixture.dll"), elsewhere.path().join("sim-fixture.dll")).unwrap();
    junction(&e.folder.join("bin"), elsewhere.path(), false);
    std::fs::write(e.folder.join(FILE_NAME), sim_manifest(r"bin\sim-fixture.dll", None)).unwrap();
    let (m, d) = read(&e.folder);
    assert!(m.unwrap().simulator.is_none());
    assert!(d.iter().any(|x| x.message.contains("junction or symbolic link")), "{d:?}");
}

#[test]
fn ap_ext_18_a_missing_module_is_a_note_and_odd_simulators_are_said() {
    let e = ext("sim-fixture.dll");
    std::fs::remove_file(e.folder.join("sim-fixture.dll")).unwrap();
    let (m, d) = read(&e.folder);
    assert!(m.unwrap().simulator.is_some());
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].problem, Problem::Note);

    let odd = ext_with(
        "sim-fixture.dll",
        "sim-fixture.dll",
        Some(sim_manifest("", Some(r#"{ "module": "sim-fixture.dll", "threads": 4 }"#))),
    );
    let (m, d) = read(&odd.folder);
    assert!(m.unwrap().simulator.is_some() && d.len() == 1 && d[0].problem == Problem::Note, "{d:?}");
    let not_object =
        ext_with("sim-fixture.dll", "sim-fixture.dll", Some(sim_manifest("", Some("\"sim-fixture.dll\""))));
    let (m, d) = read(&not_object.folder);
    assert!(m.unwrap().simulator.is_none() && d.len() == 1 && d[0].problem == Problem::Skipped, "{d:?}");
}

// ── Consent ────────────────────────────────────────────────────────────────

#[test]
fn ap_ext_18_the_first_ask_asks_and_loads_and_later_asks_reuse_it() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let path = m.simulator.as_ref().unwrap().full_path.clone();
    let sha = sha_of(&path);
    let store_dir = tempfile::tempdir().unwrap();
    let store = store_dir.path().join(consent::FILE_NAME);
    let flushed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let f2 = flushed.clone();
    let p2 = path.clone();
    let mut h = SimulatorHost::new(
        ConsentStore::new(Some(store.clone())),
        Some(Box::new(move || f2.borrow_mut().push(ffi::is_loaded(&p2)))),
    );
    assert_eq!(h.status_of(&m), Status::NotLoaded);
    assert!(!ffi::is_loaded(&path) && !store.exists());

    let mut consent = Scripted::new(&[Some(true)]);
    let first = h.get_module_blocking(&m, &mut consent.ask());
    let module = first.module.clone().unwrap();
    assert_eq!(first.status, Status::Loaded);
    assert_eq!(module.module_version(), "fixture-1");
    assert_eq!(module.sha256(), sha);
    let meta = std::fs::metadata(&path).unwrap();
    assert_eq!(
        consent.asked,
        vec![ConsentRequest {
            extension_id: SIM_ID.into(),
            extension_version: "1.0".into(),
            module_path: path.clone(),
            sha256: sha.clone(),
            changed: false,
            size: meta.len(),
            modified: meta.modified().ok(),
            previous: None,
        }]
    );
    assert!(ffi::is_loaded(&path) && h.status_of(&m) == Status::Loaded);
    assert_eq!(*flushed.borrow(), vec![false], "the journal hook runs once, before the module is in the process");
    let again = h.get_module_blocking(&m, &mut consent.ask());
    assert!(std::rc::Rc::ptr_eq(&again.module.unwrap(), &module) && consent.asked.len() == 1);
    drop((module, first));
    h.close();
    assert!(!ffi::is_loaded(&path), "closing the host unloads the module");

    let mut remembered = Scripted::new(&[]);
    let mut h = host(Some(store));
    assert_eq!(h.get_module_blocking(&m, &mut remembered.ask()).status, Status::Loaded);
    assert!(remembered.asked.is_empty(), "Load is remembered for that file");
}

#[test]
fn ap_ext_18_dont_load_is_remembered_and_load_module_asks_again() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let path = m.simulator.as_ref().unwrap().full_path.clone();
    let store_dir = tempfile::tempdir().unwrap();
    let store = store_dir.path().join(consent::FILE_NAME);
    let mut h = host(Some(store.clone()));
    let mut no = Scripted::new(&[Some(false)]);
    let declined = h.get_module_blocking(&m, &mut no.ask());
    assert_eq!(declined.status, Status::Declined);
    assert_eq!(
        declined.message.as_deref(),
        Some("The sim-fixture preview module isn't loaded: you chose not to load it.")
    );
    assert!(!ffi::is_loaded(&path) && h.diagnostics().is_empty());
    drop(h);

    let mut h = host(Some(store));
    let mut later = Scripted::new(&[Some(true)]);
    assert_eq!(h.get_module_blocking(&m, &mut later.ask()).status, Status::Declined);
    assert!(later.asked.is_empty() && !ffi::is_loaded(&path));
    let mut next = h.reconsider(&m, Waiter::Unbounded);
    let mut asked = 0;
    let result = loop {
        next = match next {
            Next::Hash(j) => h.hashed(&m, j.run()),
            Next::Ask(a) => {
                asked += 1;
                assert!(!a.request.changed);
                h.answer(&m, a.id, Some(true))
            }
            Next::Open(j) => h.opened(&m, j.run()),
            Next::Waiting => unreachable_test(),
            Next::Done(r) => break r,
        };
    };
    assert_eq!(result.status, Status::Loaded);
    assert_eq!(asked, 1);
    assert!(ffi::is_loaded(&path));
}

#[test]
fn ap_ext_18_a_changed_file_is_asked_about_again_saying_what_changed() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let path = m.simulator.as_ref().unwrap().full_path.clone();
    let old_sha = sha_of(&path);
    let old_size = std::fs::metadata(&path).unwrap().len();
    let store_dir = tempfile::tempdir().unwrap();
    let store = store_dir.path().join(consent::FILE_NAME);
    let mut h = host(Some(store.clone()));
    assert_eq!(h.get_module_blocking(&m, &mut yes()).status, Status::Loaded);
    h.close();
    drop(h);
    let old_time = std::fs::metadata(&path).unwrap().modified().unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.extend_from_slice(b"rebuilt");
    std::fs::write(&path, bytes).unwrap();
    let mut h = host(Some(store));
    let mut changed = Scripted::new(&[Some(true)]);
    assert_eq!(h.get_module_blocking(&m, &mut changed.ask()).status, Status::Loaded);
    let q = &changed.asked[0];
    assert!(q.changed && q.sha256 != old_sha);
    let p = q.previous.as_ref().unwrap();
    assert_eq!(p.sha256, old_sha);
    assert_eq!(p.size, Some(old_size));
    assert_eq!(p.modified, Some(old_time));
    let what = question::change_of(q, &question::utc_civil);
    let expected_start = format!(
        "Changed since you answered on {}: SHA-256 {} (was {}), ",
        date_of(p.answered),
        &q.sha256[..8],
        &old_sha[..8]
    );
    assert!(what.starts_with(&expected_start), "{what}");
    assert!(what.contains(&format!("{:.1} KB (+7 bytes)", (old_size + 7) as f64 / 1024.0)), "{what}");
}

fn date_of(t: std::time::SystemTime) -> String {
    let (y, m, d, _, _) = question::utc_civil(t);
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{d} {} {y:04}", MONTHS[(m - 1) as usize])
}

#[test]
fn ap_ext_18_a_missing_or_unreadable_answers_file_asks_again() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let path = m.simulator.as_ref().unwrap().full_path.clone();
    let store_dir = tempfile::tempdir().unwrap();
    let store = store_dir.path().join(consent::FILE_NAME);
    std::fs::write(&store, "{ \"modules\": [ { \"id\": ").unwrap();
    let mut corrupt = Scripted::new(&[Some(true)]);
    let mut h = host(Some(store.clone()));
    assert_eq!(h.get_module_blocking(&m, &mut corrupt.ask()).status, Status::Loaded);
    assert_eq!(corrupt.asked.len(), 1);
    drop(h);
    assert_eq!(ConsentStore::new(Some(store)).answer_for(SIM_ID, &sha_of(&path)), Some(true));
}

#[test]
fn ap_ext_18_no_answer_remembers_nothing_and_the_next_ask_asks() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let store_dir = tempfile::tempdir().unwrap();
    let mut h = host(Some(store_dir.path().join(consent::FILE_NAME)));
    let mut none = Scripted::new(&[None, Some(true)]);
    let unanswered = h.get_module_blocking(&m, &mut none.ask());
    assert_eq!(unanswered.status, Status::NotLoaded);
    assert_eq!(unanswered.message.as_deref(), Some("The sim-fixture preview module isn't loaded yet."));
    assert_eq!(h.get_module_blocking(&m, &mut none.ask()).status, Status::Loaded);
    assert_eq!(none.asked.len(), 2);
}

#[test]
fn ap_ext_18_asks_share_one_question_and_the_last_to_go_withdraws_it() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let path = m.simulator.as_ref().unwrap().full_path.clone();
    let store_dir = tempfile::tempdir().unwrap();
    let store = store_dir.path().join(consent::FILE_NAME);
    let mut h = host(Some(store.clone()));
    let Next::Hash(job) = h.request(&m, Waiter::Bounded(1)) else { unreachable_test() };
    let Next::Ask(ask) = h.hashed(&m, job.run()) else { unreachable_test() };
    assert!(matches!(h.request(&m, Waiter::Bounded(2)), Next::Waiting));
    assert_eq!(h.status_of(&m), Status::Pending);
    assert!(h.withdraw(&m, 1).is_none(), "the question stays while any ask waits");
    let Some(Next::Done(r)) = h.withdraw(&m, 2) else { unreachable_test() };
    assert_eq!(r.status, Status::NotLoaded);
    assert!(!store.exists() && h.status_of(&m) == Status::NotLoaded && !ffi::is_loaded(&path));
    // An answer to the question that went does nothing.
    assert!(matches!(h.answer(&m, ask.id, Some(true)), Next::Waiting));

    // An ask that can't stop waiting keeps the question until it is answered.
    let Next::Hash(job) = h.request(&m, Waiter::Bounded(3)) else { unreachable_test() };
    let Next::Ask(ask) = h.hashed(&m, job.run()) else { unreachable_test() };
    assert!(matches!(h.request(&m, Waiter::Unbounded), Next::Waiting));
    assert!(h.withdraw(&m, 3).is_none());
    let Next::Open(job) = h.answer(&m, ask.id, Some(true)) else { unreachable_test() };
    let Next::Done(r) = h.opened(&m, job.run()) else { unreachable_test() };
    assert_eq!(r.status, Status::Loaded);
    assert!(h.take_status_changes().iter().any(|id| id == SIM_ID));
}

fn unreachable_test() -> ! {
    panic!("the host took an unexpected step")
}

#[test]
fn ap_ext_18_answers_apex_didnt_write_are_no_answers_and_the_file_is_sealed() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let path = m.simulator.as_ref().unwrap().full_path.clone();
    let sha = sha_of(&path);
    let store_dir = tempfile::tempdir().unwrap();
    let store = store_dir.path().join(consent::FILE_NAME);
    std::fs::write(
        &store,
        format!(
            r#"{{ "modules": [ {{ "id": "{SIM_ID}", "sha256": "{sha}", "load": true, "file": "x", "answeredUtc": "2026-01-01T00:00:00Z" }} ] }}"#
        ),
    )
    .unwrap();
    let mut consent = Scripted::new(&[Some(false)]);
    let mut h = host(Some(store.clone()));
    assert_eq!(h.get_module_blocking(&m, &mut consent.ask()).status, Status::Declined);
    assert_eq!(consent.asked.len(), 1);
    assert!(!ffi::is_loaded(&path));
    let bytes = std::fs::read(&store).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains(SIM_ID));
    let utf16: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    assert!(!String::from_utf16_lossy(&utf16).contains(SIM_ID));
    assert_eq!(ConsentStore::new(Some(store)).answer_for(SIM_ID, &sha), Some(false));
}

#[test]
fn ap_ext_18_the_user_store_lives_in_the_local_folder() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        ConsentStore::in_folder(Some(dir.path())).file_path(),
        Some(dir.path().join(consent::FILE_NAME).as_path())
    );
    assert_eq!(ConsentStore::in_folder(None).file_path(), None);
}
