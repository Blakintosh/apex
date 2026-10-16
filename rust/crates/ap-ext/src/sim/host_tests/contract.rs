//! Failures, steps, the header's contract, imports and links.

#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used, reason = "a test fails by panicking")]

use super::*;

// ── Failures: each one a sentence ─────────────────────────────────────────────

fn fails(dll: &str, prepare: impl FnOnce(&Path), expect: &str) {
    let e = ext(dll);
    prepare(&e.folder);
    let m = manifest(&e);
    let mut h = host(None);
    let r = h.create_blocking(&request(&m, &[("fxEnabled", "1")]), &mut yes());
    let reported = said(&mut h);
    assert!(r.simulation.is_none() && r.status == Status::Failed, "{dll}: {:?}", r.message);
    assert!(r.message.as_deref().unwrap_or("").contains(expect), "{dll}: {:?}", r.message);
    assert_eq!(reported.len(), 1, "{reported:?}");
    assert!(reported[0].contains(expect) && reported[0].starts_with("sim-fixture: its preview module"), "{reported:?}");
    assert_eq!(h.status_of(&m), Status::Failed);
    assert_eq!(h.get_module_blocking(&m, &mut yes()).status, Status::Failed);
    assert!(said(&mut h).is_empty(), "said once");
}

#[test]
fn ap_ext_19_modules_that_cant_be_used_are_one_plain_diagnostic() {
    fails("sim-fixture.dll", |f| std::fs::remove_file(f.join("sim-fixture.dll")).unwrap(), "isn't there");
    fails("sim-fixture-x86.dll", |_| {}, "isn't a 64-bit Windows DLL");
    fails(
        "sim-fixture.dll",
        |f| std::fs::write(f.join("sim-fixture.dll"), "not a module").unwrap(),
        "isn't a 64-bit Windows DLL",
    );
    fails(
        "sim-fixture-abi2.dll",
        |_| {},
        "is built for version 2 of Apex's preview interface; this Apex knows version 1",
    );
    fails("sim-fixture-wrongid.dll", |_| {}, "says it belongs to 'someone-else', not sim-fixture");
    fails("sim-fixture-nostep.dll", |_| {}, "doesn't export apex_sim_step");
    fails(
        "sim-fixture-infoabi.dll",
        |_| {},
        "says it is built for version 1 of Apex's preview interface, but apex_sim_info says version 2",
    );
    fails("sim-fixture-idspace.dll", |_| {}, "says it belongs to 'sim-fixture ', not sim-fixture");
}

#[test]
fn ap_ext_19_a_module_moved_behind_a_junction_after_reading_is_refused_at_load() {
    let e = ext_with("sim-fixture.dll", r"bin\sim-fixture.dll", None);
    let m = manifest(&e);
    let target = tempfile::tempdir().unwrap();
    std::fs::rename(e.folder.join(r"bin\sim-fixture.dll"), target.path().join("sim-fixture.dll")).unwrap();
    std::fs::remove_dir(e.folder.join("bin")).unwrap();
    junction(&e.folder.join("bin"), target.path(), false);
    let mut h = host(None);
    let r = h.create_blocking(&request(&m, &[]), &mut yes());
    assert_eq!(r.status, Status::Failed);
    assert!(r.message.unwrap().contains("junction or symbolic link"));
}

#[test]
fn ap_ext_19_create_refusing_a_weapon_and_failed_steps() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let path = m.simulator.as_ref().unwrap().full_path.clone();
    let mut h = host(None);
    let refused =
        h.create_blocking(&request(&m, &[("fxMode", "create-fail"), ("fxNote", "no kick table")]), &mut yes());
    assert!(refused.simulation.is_none() && refused.status == Status::Loaded);
    assert_eq!(refused.message.as_deref(), Some("sim-fixture can't preview this weapon: no kick table"));
    let mut fine = h.create_blocking(&request(&m, &[("fxGain", "1")]), &mut yes()).simulation.unwrap();
    assert!(fine.is_alive() && said(&mut h).is_empty());

    let mut sim = h
        .create_blocking(&request(&m, &[("fxMode", "step-fail"), ("fxNote", "spring blew up")]), &mut yes())
        .simulation
        .unwrap();
    for _ in 0..MAX_FAILURES_IN_A_ROW - 1 {
        let f = sim.step(1.0 / 60.0, 0.0, 0);
        assert!(!f.ok && f.note == "spring blew up" && f.supported == Parts::NONE);
    }
    assert!(sim.is_alive() && said(&mut h).is_empty());
    assert!(fine.step(1.0 / 60.0, 0.0, 0).ok, "a good step in between starts the count again");
    for _ in 0..MAX_FAILURES_IN_A_ROW - 1 {
        assert!(!sim.step(1.0 / 60.0, 0.0, 0).ok);
    }
    let before = ffi::fixture::counter(&path, "fixture_steps").unwrap();
    let last = sim.step(1.0 / 60.0, 0.0, 0);
    let after_off = fine.step(1.0 / 60.0, 0.0, 0);
    let reported = said(&mut h);
    assert!(!last.ok && !sim.is_alive() && !fine.is_alive() && !after_off.ok);
    assert_eq!(reported.len(), 1);
    assert!(reported[0].starts_with(
        "sim-fixture: Apex turned off its preview module until it restarts: it failed 10 steps in a row (the last: spring blew up)"
    ));
    assert_eq!(
        last.note,
        "Apex turned off the sim-fixture preview module until it restarts. Editing and saving work as usual."
    );
    assert_eq!(ffi::fixture::counter(&path, "fixture_steps"), Some(before + 1));
    assert_eq!(h.status_of(&m), Status::TurnedOff);
    assert_eq!(h.create_blocking(&request(&m, &[]), &mut yes()).status, Status::TurnedOff);
}

#[test]
fn ap_ext_19_a_write_past_the_output_turns_it_off_and_nan_is_a_failed_step() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let mut h = host(None);
    let mut s = h.create_blocking(&request(&m, &[("fxMode", "overrun")]), &mut yes()).simulation.unwrap();
    let frame = s.step(0.5, 0.0, 0);
    let reported = said(&mut h);
    assert!(
        !frame.ok && !s.is_alive() && reported.len() == 1 && reported[0].contains("wrote past the end of the output")
    );

    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let mut h = host(None);
    let mut s = h.create_blocking(&request(&m, &[("fxMode", "nan")]), &mut yes()).simulation.unwrap();
    let frame = s.step(0.5, 0.0, 0);
    assert!(!frame.ok && s.is_alive() && said(&mut h).is_empty());
    assert_eq!(frame.note, "The preview module returned motion that isn't a number.");
}

// ── Steps ─────────────────────────────────────────────────────────────────────

#[test]
fn ap_ext_19_steps_are_exactly_the_fixtures_functions_of_keys_and_inputs() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let path = m.simulator.as_ref().unwrap().full_path.clone();
    let mut h = host(None);
    let pairs = [("fxEnabled", "1"), ("fxGain", "2"), ("fxMode", ""), ("fxNote", "Rückstoß ✓"), ("fxRow1", "3")];
    let mut sim = h.create_blocking(&request(&m, &pairs), &mut yes()).simulation.unwrap();
    let is = |f: &Frame, va: [f32; 3], vo: [f32; 3], ga: [f32; 3], go: [f32; 3]| {
        f.ok && f.supported == Parts::ALL
            && f.view_angles == va
            && f.view_origin == vo
            && f.gun_angles == ga
            && f.gun_origin == go
            && f.note.is_empty()
    };
    let f = 102.0; // 'f', the last key's first byte
    let s1 = sim.step(0.5, 0.25, 3);
    let s2 = sim.step(0.25, 1.0, 0);
    sim.reset();
    let s3 = sim.step(0.5, 0.0, 1);
    assert!(is(&s1, [1.0, 0.25, 3.0], [5.0, 1.0, 0.5], [4.0, f, 1.0], [-2.0, -0.5, 4.0]), "{s1:?}");
    assert!(is(&s2, [1.5, 1.0, 3.0], [5.0, 2.0, 0.25], [4.0, f, 1.0], [-2.0, -0.75, 5.0]), "{s2:?}");
    assert!(is(&s3, [1.0, 0.0, 1.0], [5.0, 1.0, 0.5], [4.0, f, 1.0], [-2.0, -0.5, 2.0]), "{s3:?}");
    assert_eq!(sim.step(0.5, 7.0, 0).view_angles[1], 1.0, "ads is clamped to 0..1");
    let zero = sim.step(0.0, 0.0, 0);
    assert!(!zero.ok && zero.note == "A step needs a time above zero.");

    let mut partial = h
        .create_blocking(
            &request(&m, &[("fxMode", "unsupported"), ("fxNote", "Rückstoß ✓ — only the view")]),
            &mut yes(),
        )
        .simulation
        .unwrap();
    let p = partial.step(0.5, 0.0, 0);
    assert!(p.ok && p.supported == Parts::VIEW_ANGLES && p.view_angles[0] == 0.5);
    assert!(p.view_origin == [0.0; 3] && p.gun_angles == [0.0; 3] && p.gun_origin == [0.0; 3]);
    assert_eq!(p.note, "Rückstoß ✓ — only the view");
    drop(partial);

    // 1,000 steps and 1,000 simulations made and closed keep nothing in the module.
    for i in 0..1000u32 {
        sim.step(1.0 / 60.0, 0.5, u32::from(i % 3 == 0));
    }
    for _ in 0..1000 {
        let mut s = h.create_blocking(&request(&m, &pairs), &mut yes()).simulation.unwrap();
        s.step(1.0 / 60.0, 0.0, 0);
    }
    assert_eq!(ffi::fixture::counter(&path, "fixture_live"), Some(1));

    // Shutdown: what the preview left alive is destroyed, the module freed, and a late call is harmless.
    h.close();
    let late = sim.step(1.0 / 60.0, 0.0, 0);
    sim.reset();
    assert!(!ffi::is_loaded(&path) && !sim.is_alive() && !late.ok);
    drop(sim);
}

// ── The header's contract ─────────────────────────────────────────────────────

#[test]
fn ap_ext_19_a_step_that_changes_the_floating_point_state_is_put_back_and_failed() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let mut h = host(None);
    let mut sim = h.create_blocking(&request(&m, &[("fxMode", "fpu")]), &mut yes()).simulation.unwrap();
    let before = ffi::fp_state();
    let frame = sim.step(1.0 / 60.0, 0.0, 0);
    assert_eq!(ffi::fp_state(), before);
    assert!(!frame.ok && frame.note.contains("floating-point") && sim.is_alive());
}

#[test]
fn ap_ext_19_a_create_writing_past_its_message_space_turns_the_module_off() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let path = m.simulator.as_ref().unwrap().full_path.clone();
    let mut h = host(None);
    let one = h.create_blocking(&request(&m, &[("fxGain", "1")]), &mut yes());
    assert_eq!(ffi::fixture::counter(&path, "fixture_live"), Some(1));
    drop(one);
    let overrun = h.create_blocking(&request(&m, &[("fxMode", "create-overrun")]), &mut yes());
    assert!(overrun.simulation.is_none() && overrun.status == Status::TurnedOff);
    assert_eq!(ffi::fixture::counter(&path, "fixture_live"), Some(0));
}

#[test]
fn ap_ext_19_slow_calls_are_named_once_and_counted() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let mut h = host(None);
    let mut slow = h.create_blocking(&request(&m, &[("fxMode", "slow-step")]), &mut yes()).simulation.unwrap();
    let first = slow.step(1.0 / 60.0, 0.0, 0);
    let reports = h.take_reports();
    assert!(first.ok && slow.is_alive() && reports.len() == 1);
    assert!(reports[0].0.message.contains("took") && reports[0].0.message.contains("ms for one step"));
    assert!(!reports[0].0.message.contains('!') && reports[0].1.contains("sim-fixture.dll"));
    let mut last = Frame::default();
    for _ in 0..MAX_FAILURES_IN_A_ROW - 1 {
        last = slow.step(1.0 / 60.0, 0.0, 0);
    }
    let reports = said(&mut h);
    assert!(!slow.is_alive() && !last.ok && reports.len() == 1 && reports[0].contains("too slow"));
    assert_eq!(h.status_of(&m), Status::TurnedOff);

    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let mut h = host(None);
    let made = h.create_blocking(&request(&m, &[("fxMode", "slow-create")]), &mut yes()).simulation;
    let reports = said(&mut h);
    assert!(made.is_some_and(|s| s.is_alive()));
    assert!(reports.len() == 1 && reports[0].contains("ms to start a simulation"), "{reports:?}");
}

#[test]
fn ap_ext_19_the_journal_hook_runs_before_every_create() {
    let e = ext("sim-fixture.dll");
    let m = manifest(&e);
    let count = std::rc::Rc::new(std::cell::Cell::new(0));
    let c = count.clone();
    let mut h = SimulatorHost::new(ConsentStore::new(None), Some(Box::new(move || c.set(c.get() + 1))));
    let first = h.create_blocking(&request(&m, &[]), &mut yes());
    let second = h.create_blocking(&request(&m, &[("fxGain", "7")]), &mut yes());
    assert!(first.simulation.is_some() && second.simulation.is_some());
    assert_eq!(count.get(), 3, "once before the load, then before each create");
}

// ── Imports and links ─────────────────────────────────────────────────────────

#[test]
fn ap_ext_18_a_module_that_needs_a_dll_beside_it_is_refused_before_the_question() {
    for dll in ["sim-fixture-sibling.dll", "sim-fixture-delay.dll"] {
        let e = ext(dll);
        std::fs::copy(built().join("sim-helper.dll"), e.folder.join("sim-helper.dll")).unwrap();
        let m = manifest(&e);
        let mut consent = Scripted::new(&[Some(true)]);
        let mut h = host(None);
        let r = h.get_module_blocking(&m, &mut consent.ask());
        assert_eq!(r.status, Status::Failed, "{dll}");
        assert!(r.message.unwrap().contains("needs sim-helper.dll, which isn't part of Windows"));
        assert!(consent.asked.is_empty() && !ffi::is_loaded(&m.simulator.as_ref().unwrap().full_path));
        assert!(!ffi::is_loaded(&e.folder.join("sim-helper.dll")));
        assert_eq!(said(&mut h).len(), 1);
    }
}

#[test]
fn ap_ext_18_windows_supplies_api_sets_known_dlls_and_system32_by_bare_name() {
    let w = WindowsDlls::of_this_computer();
    let system = ffi::system_directory().unwrap();
    for ok in [
        "kernel32.dll",
        "KERNEL32.dll",
        "ntdll.dll",
        "dbghelp.dll",
        "api-ms-win-crt-runtime-l1-1-0.dll",
        "ext-ms-win-ntuser-window-l1-1-0.dll",
    ] {
        assert!(w.is_windows(ok), "{ok}");
    }
    let full = system.join("kernel32.dll").to_string_lossy().into_owned();
    for bad in ["sim-helper.dll", r"..\kernel32.dll", full.as_str(), "kernel32.dll\u{202E}", "", "."] {
        assert!(!w.is_windows(bad), "{bad}");
    }
    let mut checked = 0;
    for entry in std::fs::read_dir(built()).unwrap() {
        let p = entry.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if !name.starts_with("sim-fixture")
            || name.contains("sibling")
            || name.contains("delay")
            || name.contains("x86")
        {
            continue;
        }
        assert_eq!(w.problem(&std::fs::read(&p).unwrap()), None, "{name}");
        checked += 1;
    }
    assert!(checked >= 6);
    let delay = image::imports(&std::fs::read(built().join("sim-fixture-delay.dll")).unwrap()).unwrap();
    assert!(delay.iter().any(|n| n == "sim-helper.dll"));
    let sibling = std::fs::read(built().join("sim-fixture-sibling.dll")).unwrap();
    assert!(w.problem(&sibling[..0x200]).is_some_and(|p| !p.is_empty()));
    let mut garbage = sibling.clone();
    let mut x: u32 = 7;
    for b in &mut garbage[0x200..] {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        *b = (x >> 16) as u8;
    }
    assert!(w.problem(&garbage).is_some_and(|p| !p.is_empty()));
}

#[test]
fn ap_ext_18_an_extension_folder_that_is_a_junction_is_left_out() {
    let real_dir = tempfile::tempdir().unwrap();
    let real = real_dir.path().join(SIM_ID);
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join(FILE_NAME), sim_manifest("sim-fixture.dll", None)).unwrap();
    std::fs::copy(built().join("sim-fixture.dll"), real.join("sim-fixture.dll")).unwrap();
    let linked = tempfile::tempdir().unwrap();
    junction(&linked.path().join(SIM_ID), &real, false);
    let loaded = loader::load_all(linked.path());
    assert!(loaded.manifests.is_empty());
    assert_eq!(loaded.diagnostics.len(), 1);
    assert_eq!(loaded.diagnostics[0].problem, Problem::Disabled);
    assert!(loaded.diagnostics[0].message.contains("junction or symbolic link"));
    let why = loader::check_module_path(&linked.path().join(SIM_ID), "sim-fixture.dll");
    assert!(why.is_some_and(|w| w.contains("junction")));
}

#[test]
fn ap_ext_18_retargeting_a_junction_after_hashing_still_loads_the_hashed_file() {
    let good = tempfile::tempdir().unwrap();
    let evil = tempfile::tempdir().unwrap();
    for (root, dll) in [(good.path(), "sim-fixture.dll"), (evil.path(), "sim-fixture-wrongid.dll")] {
        std::fs::create_dir_all(root.join(SIM_ID)).unwrap();
        std::fs::write(root.join(SIM_ID).join(FILE_NAME), sim_manifest("sim-fixture.dll", None)).unwrap();
        std::fs::copy(built().join(dll), root.join(SIM_ID).join("sim-fixture.dll")).unwrap();
    }
    let holder = tempfile::tempdir().unwrap();
    let parent = holder.path().join("extensions");
    junction(&parent, good.path(), false);
    let m = loader::load_all(&parent).manifests.remove(0);
    let (p2, e2) = (parent.clone(), evil.path().to_path_buf());
    let swapped = std::rc::Rc::new(std::cell::Cell::new(false));
    let s2 = swapped.clone();
    let mut h = SimulatorHost::new(
        ConsentStore::new(None),
        Some(Box::new(move || {
            if !s2.get() {
                junction(&p2, &e2, true);
                s2.set(true);
            }
        })),
    );
    let mut consent = Scripted::new(&[Some(true)]);
    let r = h.get_module_blocking(&m, &mut consent.ask());
    assert!(swapped.get());
    assert_eq!(r.status, Status::Loaded, "{:?}", r.message);
    assert_eq!(r.module.unwrap().sha256(), consent.asked[0].sha256);
    assert!(ffi::is_loaded(&good.path().join(SIM_ID).join("sim-fixture.dll")));
    assert!(!ffi::is_loaded(&evil.path().join(SIM_ID).join("sim-fixture.dll")));
    h.close();
    let _ = std::fs::remove_dir(&parent);
}
