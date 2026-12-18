//! The save service on temp files only (C# Apex.Shots `SaveChecks.InterferenceChecks`, `BackupChecks`,
//! `ExtensionChecks` and `HardeningChecks`, the service-level cases). Every service writes under its test's temp
//! folder: its backup store and its write guard are rooted there.

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ap_gdt::edits::{AssetConflictKind, AssetEdit, DiskRef, ValueMap};
use ap_gdt::encoding::GdtEncoding;
use ap_gdt::layout::{self, Layout};

use super::*;
use crate::backup::DEFAULT_KEEP;
use crate::wait::Waiter;

const SMALL_GDT: &str = "{\r\n\t\"alpha\" ( \"xmodel.gdf\" )\r\n\t{\r\n\t\t\"filename\" \"a.xmodel_bin\"\r\n\t\t\"type\" \"rigid\"\r\n\t}\r\n\t\"beta\" ( \"xmodel.gdf\" )\r\n\t{\r\n\t\t\"filename\" \"b.xmodel_bin\"\r\n\t\t\"type\" \"rigid\"\r\n\t}\r\n}\r\n";

const WEAPON_GDT: &str = "{\r\n\t\"ar_foo_zm\" ( \"weapon.gdf\" )\r\n\t{\r\n\t\t\"displayName\" \"Foo\"\r\n\t\t\"weaponClass\" \"rifle\"\r\n\t}\r\n\t\"ar_bar_zm\" ( \"weapon.gdf\" )\r\n\t{\r\n\t\t\"displayName\" \"Bar\"\r\n\t}\r\n}\r\n";

const WEAPON_GDTX: &str = "{\r\n\t\"ar_foo_zm\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtEnabled\" \"1\"\r\n\t\t\"wtKick1\" \"0.5\"\r\n\t}\r\n\t\"ar_foo_zm\" ( \"other-ext\" )\r\n\t{\r\n\t\t\"oxPath\" \"a\\\\b\\c\"\r\n\t}\r\n\t\"ghost_gun\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtKick1\" \"0.9\"\r\n\t}\r\n}\r\n";

const ONE_BLOCK_GDTX: &str = "{\r\n\t\"ar_foo_zm\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtKick1\" \"1\"\r\n\t}\r\n}\r\n";

// ── Fixtures ────────────────────────────────────────────────────────────────

/// A virtual clock: waits only move it, and are recorded. `on_wait` runs after each wait with the time so far.
#[derive(Clone)]
struct FakeClock(Arc<Mutex<ClockState>>);

struct ClockState {
    start: Instant,
    elapsed: Duration,
    waits: Vec<Duration>,
    on_wait: Option<Box<dyn FnMut(Duration) + Send>>,
}

impl FakeClock {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(ClockState {
            start: Instant::now(),
            elapsed: Duration::ZERO,
            waits: Vec::new(),
            on_wait: None,
        })))
    }

    fn on_wait(&self, f: impl FnMut(Duration) + Send + 'static) {
        self.0.lock().unwrap().on_wait = Some(Box::new(f));
    }

    fn waits(&self) -> Vec<Duration> {
        self.0.lock().unwrap().waits.clone()
    }

    fn elapsed(&self) -> Duration {
        self.0.lock().unwrap().elapsed
    }
}

impl Waiter for FakeClock {
    fn now(&self) -> Instant {
        let s = self.0.lock().unwrap();
        s.start + s.elapsed
    }

    fn wait(&self, duration: Duration) {
        let mut s = self.0.lock().unwrap();
        s.elapsed += duration;
        s.waits.push(duration);
        let elapsed = s.elapsed;
        if let Some(f) = s.on_wait.as_mut() {
            f(elapsed);
        }
    }
}

/// A temp folder every write of the test stays in.
struct Env {
    _dir: tempfile::TempDir,
    root: PathBuf,
    clock: FakeClock,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::normalize(&dir.path().to_string_lossy()).unwrap();
        Self { _dir: dir, root, clock: FakeClock::new() }
    }

    fn guard(&self) -> WriteGuard {
        WriteGuard::new(Some(&self.root.to_string_lossy()))
    }

    fn store(&self) -> BackupStore {
        BackupStore::new(self.root.join("backups"), DEFAULT_KEEP, self.guard())
    }

    fn service(&self) -> GdtSaveService {
        GdtSaveService::new(self.store(), GdtEncoding::western()).with_waiter(self.clock.clone())
    }

    /// Writes `text` to `name` under the root and returns its path and stamp.
    fn file(&self, name: &str, text: &str) -> (PathBuf, GdtStamp) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        let stamp = GdtStamp::read(&path).unwrap().0;
        (path, stamp)
    }
}

fn text(path: &Path) -> String {
    String::from_utf8(fs::read(path).unwrap()).unwrap()
}

fn disk_ref(a: &layout::AssetSpan) -> DiskRef {
    DiskRef {
        name: a.name.clone(),
        parent: a.is_derived.then(|| a.type_or_parent.clone()),
        body_offset: a.body_start,
        gdf_type: (!a.is_derived).then(|| a.type_or_parent.clone()),
    }
}

/// The edit that sets `key` of the `nth` asset named `asset` (by file order) to `value`, made against `file`.
fn set_nth(file: &str, asset: &str, nth: usize, key: &str, value: Option<&str>) -> AssetEdit {
    let enc = GdtEncoding::western();
    let layout = Layout::scan(file.as_bytes(), enc);
    let a = layout.assets.iter().filter(|a| a.name == asset).nth(nth).unwrap();
    let mut set = ValueMap::new();
    set.insert(key, value.map(str::to_owned));
    AssetEdit {
        disk: Some(disk_ref(a)),
        name: a.name.clone(),
        gdf_type: if a.is_derived { String::new() } else { a.type_or_parent.clone() },
        parent: a.is_derived.then(|| a.type_or_parent.clone()),
        set: Some(set),
        baseline: Some(layout::read_values(a.body(file.as_bytes()), enc)),
        ..AssetEdit::default()
    }
}

fn set(file: &str, asset: &str, key: &str, value: &str) -> AssetEdit {
    set_nth(file, asset, 0, key, Some(value))
}

/// Deletes every block (asset) of `file`.
fn delete_all(file: &str) -> Vec<AssetEdit> {
    let enc = GdtEncoding::western();
    let layout = Layout::scan(file.as_bytes(), enc);
    layout
        .assets
        .iter()
        .map(|a| AssetEdit {
            disk: Some(disk_ref(a)),
            delete: true,
            name: a.name.clone(),
            gdf_type: a.type_or_parent.clone(),
            baseline: Some(layout::read_values(a.body(file.as_bytes()), enc)),
            ..AssetEdit::default()
        })
        .collect()
}

/// A new asset (or block) with `values`.
fn new_asset(name: &str, gdf_type: &str, values: &[(&str, &str)]) -> AssetEdit {
    AssetEdit {
        name: name.to_owned(),
        gdf_type: gdf_type.to_owned(),
        full: Some(values.iter().map(|&(k, v)| (k, v.to_owned())).collect()),
        ..AssetEdit::default()
    }
}

fn request(path: &Path, expected: Option<GdtStamp>, edits: Vec<AssetEdit>) -> SaveRequest {
    SaveRequest { path: path.to_path_buf(), expected, edits, ..SaveRequest::default() }
}

/// The usual edit: alpha's type, rigid to animated.
fn alpha_animated(path: &Path, stamp: GdtStamp) -> SaveRequest {
    request(path, Some(stamp), vec![set(SMALL_GDT, "alpha", "type", "animated")])
}

const ALPHA_ANIMATED: &str = "{\r\n\t\"alpha\" ( \"xmodel.gdf\" )\r\n\t{\r\n\t\t\"filename\" \"a.xmodel_bin\"\r\n\t\t\"type\" \"animated\"\r\n\t}\r\n\t\"beta\" ( \"xmodel.gdf\" )\r\n\t{\r\n\t\t\"filename\" \"b.xmodel_bin\"\r\n\t\t\"type\" \"rigid\"\r\n\t}\r\n}\r\n";

/// The file holds `expected` and no `.apex-tmp` is beside it.
fn untouched(path: &Path, expected: &str) -> bool {
    text(path) == expected && !temp_path(path).exists()
}

fn save_one(service: &GdtSaveService, r: SaveRequest) -> FileResult {
    let mut result = service.save(&[r]).unwrap();
    assert_eq!(result.files.len(), 1);
    result.files.remove(0)
}

/// Opens `path` as another program would: for reading (and writing, with `write`), sharing `share`.
fn hold(path: &Path, write: bool, share: u32) -> File {
    OpenOptions::new().read(true).write(write).share_mode(share).open(path).unwrap()
}

fn set_read_only(path: &Path, on: bool) {
    let mut p = fs::metadata(path).unwrap().permissions();
    p.set_readonly(on);
    fs::set_permissions(path, p).unwrap();
}

// ── The sequence, end to end ───────────────────────────────────────────────

#[test]
fn an_edit_is_written_verified_and_backed_up() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    let r = save_one(&env.service(), alpha_animated(&p, stamp));
    assert_eq!(r.status, SaveStatus::Saved);
    assert_eq!(r.message, "Saved i.gdt.");
    assert!(r.replaced && !r.removed && !r.changed_on_disk && r.succeeded());
    assert!(untouched(&p, ALPHA_ANIMATED));
    assert_eq!(r.stamp.unwrap().content, ap_gdt::stamp::Stamp::of(ALPHA_ANIMATED.as_bytes()));
    assert_eq!(text(r.backup_path.as_ref().unwrap()), SMALL_GDT);
    assert!(r.splice.as_ref().is_some_and(|s| s.changed));
}

#[test]
fn the_guard_refuses_a_save_outside_its_root_before_touching_anything() {
    let env = Env::new();
    let outside = tempfile::tempdir().unwrap();
    let p = outside.path().join("g.gdt");
    fs::write(&p, SMALL_GDT).unwrap();
    let stamp = GdtStamp::read(&p).unwrap().0;
    let err = env.service().save(&[alpha_animated(&p, stamp)]).unwrap_err();
    assert!(matches!(err, SaveError::Guard(_)), "{err}");
    assert!(untouched(&p, SMALL_GDT));
    assert!(!env.root.join("backups").exists());
}

#[test]
fn edits_that_change_nothing_write_nothing_unless_forced() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    let same = || request(&p, Some(stamp), vec![set(SMALL_GDT, "alpha", "type", "rigid")]);
    let r = save_one(&env.service(), same());
    assert_eq!(r.status, SaveStatus::Unchanged);
    assert!(r.succeeded() && r.message.is_empty() && r.backup_path.is_none() && !r.replaced);
    assert!(r.stamp.unwrap().same_content(&stamp));
    assert!(env.store().list(&p).is_empty());

    let mut forced = env.service();
    forced.write_even_if_unchanged = true;
    let r = save_one(&forced, same());
    assert_eq!(r.status, SaveStatus::Saved);
    assert!(r.replaced && untouched(&p, SMALL_GDT));
}

// ── Interference (C# InterferenceChecks) ────────────────────────────────────

#[test]
fn a_file_open_for_writing_elsewhere_is_locked_and_saves_once_closed() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    let writer = hold(&p, true, 0x3);
    let r = save_one(&env.service(), alpha_animated(&p, stamp));
    drop(writer);
    assert_eq!(r.status, SaveStatus::Locked);
    assert_eq!(
        r.message,
        "i.gdt is open in another program. Close it there (or wait for the build to finish) and save again."
    );
    assert!(r.detail.is_some() && r.backup_path.is_none() && untouched(&p, SMALL_GDT));
    let retry = save_one(&env.service(), alpha_animated(&p, stamp));
    assert_eq!(retry.status, SaveStatus::Saved);
    assert!(untouched(&p, ALPHA_ANIMATED));
}

#[test]
fn a_file_held_with_no_sharing_fails_the_preflight_read() {
    // C# oddity kept: no reader gets in, so the preflight's read fails before the lock step could say Locked.
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    let exclusive = hold(&p, true, 0);
    let r = save_one(&env.service(), alpha_animated(&p, stamp));
    drop(exclusive);
    assert_eq!(r.status, SaveStatus::Failed);
    assert_eq!(r.message, "Apex couldn't read i.gdt.");
    assert!(untouched(&p, SMALL_GDT));
}

#[test]
fn a_change_on_disk_is_a_conflict_listing_the_overlap_and_keeping_yours_writes_over_it() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    let external = SMALL_GDT.replacen("\"type\" \"rigid\"", "\"type\" \"skinned\"", 1);
    fs::write(&p, &external).unwrap();
    let r = save_one(&env.service(), alpha_animated(&p, stamp));
    assert_eq!(r.status, SaveStatus::Conflict);
    assert_eq!(r.message, "i.gdt changed on disk since Apex read it.");
    assert!(r.changed_on_disk && untouched(&p, &external) && r.backup_path.is_none());
    let c = &r.conflicts[0];
    assert_eq!((c.kind, c.asset.as_str(), c.keys.len()), (AssetConflictKind::ValuesChanged, "alpha", 1));
    let k = &c.keys[0];
    assert_eq!(
        (k.key.as_str(), k.was.as_deref(), k.on_disk.as_deref(), k.mine.as_deref()),
        ("type", Some("rigid"), Some("skinned"), Some("animated"))
    );
    assert!(r.stamp.unwrap().content == ap_gdt::stamp::Stamp::of(external.as_bytes()));

    // The user keeps theirs: the same edit without its baseline, against the file as it is now.
    let mut keep = set(SMALL_GDT, "alpha", "type", "animated");
    keep.baseline = None;
    let r2 = save_one(&env.service(), request(&p, r.stamp, vec![keep]));
    assert_eq!(r2.status, SaveStatus::Saved);
    assert!(untouched(&p, ALPHA_ANIMATED));
}

#[test]
fn a_change_elsewhere_is_a_conflict_with_nothing_overlapping_and_saving_again_keeps_both() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    let elsewhere = SMALL_GDT.replace("b.xmodel_bin", "b2.xmodel_bin");
    fs::write(&p, &elsewhere).unwrap();
    let r = save_one(&env.service(), alpha_animated(&p, stamp));
    assert_eq!(r.status, SaveStatus::Conflict);
    assert!(r.conflicts.is_empty() && r.problems.is_empty() && r.changed_on_disk);
    let r2 = save_one(&env.service(), alpha_animated(&p, r.stamp.unwrap()));
    assert_eq!(r2.status, SaveStatus::Saved);
    assert!(untouched(&p, &ALPHA_ANIMATED.replace("b.xmodel_bin", "b2.xmodel_bin")));
}

#[test]
fn a_write_between_preflight_and_lock_is_caught_under_the_lock() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    let sneaky = SMALL_GDT.replace("a.xmodel_bin", "sneaky.xmodel_bin");
    let mut svc = env.service();
    let write = sneaky.clone();
    svc.hooks.after_preflight = Some(Box::new(move |path| {
        fs::write(path, &write).unwrap();
        Ok(())
    }));
    let r = save_one(&svc, alpha_animated(&p, stamp));
    assert_eq!(r.status, SaveStatus::Conflict);
    assert!(r.changed_on_disk && untouched(&p, &sneaky) && r.backup_path.is_none());
    assert_eq!(r.stamp.unwrap().content, ap_gdt::stamp::Stamp::of(sneaky.as_bytes()));
}

/// A hook that opens the file for reading (sharing `share`) and keeps the handle in `held`.
fn holding_hook(held: &Arc<Mutex<Option<File>>>, only: Option<PathBuf>, share: u32) -> SaveHook {
    let held = Arc::clone(held);
    Box::new(move |path| {
        if only.as_deref().is_none_or(|o| o == path) {
            *held.lock().unwrap() = Some(hold(path, false, share));
        }
        Ok(())
    })
}

#[test]
fn a_handle_held_through_the_swap_is_retried_for_the_budget_then_reported() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    let held = Arc::new(Mutex::new(None));
    let mut svc = env.service();
    svc.hooks.before_swap = Some(holding_hook(&held, None, 0x1));
    let r = save_one(&svc, alpha_animated(&p, stamp));
    drop(held.lock().unwrap().take());
    assert_eq!(r.status, SaveStatus::Locked);
    assert_eq!(
        r.message,
        "i.gdt is in use by another program, so Apex couldn't replace it. The file is unchanged; save again in a moment."
    );
    assert!(!r.replaced && untouched(&p, SMALL_GDT) && r.detail.is_some());
    // 25 ms doubling to a 200 ms cap, until the one-second budget is spent.
    let ms: Vec<u64> = env.clock.waits().iter().map(|d| u64::try_from(d.as_millis()).unwrap()).collect();
    assert_eq!(ms, [25, 50, 100, 200, 200, 200, 200, 200]);
    assert!(env.clock.elapsed() >= Duration::from_secs(1));
    // The backup was taken while staging and stays.
    assert_eq!(text(r.backup_path.as_ref().unwrap()), SMALL_GDT);
}

#[test]
fn a_handle_released_within_the_retry_window_lets_the_save_through() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    let held = Arc::new(Mutex::new(None));
    let mut svc = env.service();
    svc.hooks.before_swap = Some(holding_hook(&held, None, 0x1));
    let release = Arc::clone(&held);
    env.clock.on_wait(move |elapsed| {
        if elapsed >= Duration::from_millis(250) {
            drop(release.lock().unwrap().take());
        }
    });
    let r = save_one(&svc, alpha_animated(&p, stamp));
    assert_eq!(r.status, SaveStatus::Saved);
    assert!(untouched(&p, ALPHA_ANIMATED));
    assert!(env.clock.elapsed() < Duration::from_secs(1));
}

#[test]
fn a_crash_between_stage_and_swap_leaves_the_original_and_the_next_save_cleans_up() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    let mut svc = env.service();
    svc.hooks.before_swap = Some(Box::new(|_| Err(Interrupted)));
    assert_eq!(svc.save(&[alpha_animated(&p, stamp)]).unwrap_err(), SaveError::Interrupted(Interrupted));
    assert!(temp_path(&p).is_file(), "the staged file is left, as a killed process would leave it");
    assert_eq!(text(&p), SMALL_GDT);
    // The lock was released with the save.
    drop(hold(&p, true, 0));
    let r = save_one(&env.service(), alpha_animated(&p, stamp));
    assert_eq!(r.status, SaveStatus::Saved);
    assert!(untouched(&p, ALPHA_ANIMATED));
}

#[test]
fn a_read_only_file_is_refused_with_no_write_and_no_backup() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    set_read_only(&p, true);
    let r = save_one(&env.service(), alpha_animated(&p, stamp));
    set_read_only(&p, false);
    assert_eq!(r.status, SaveStatus::ReadOnly);
    assert_eq!(r.message, "i.gdt is read-only. Clear its read-only attribute (or check it out) and save again.");
    assert!(untouched(&p, SMALL_GDT) && r.backup_path.is_none() && env.store().list(&p).is_empty());
}

#[test]
fn a_write_in_the_swap_window_fails_verification_and_keeps_the_backup() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    let mut svc = env.service();
    svc.hooks.after_swap = Some(Box::new(|path| {
        fs::write(path, "{\r\n}\r\n").unwrap();
        Ok(())
    }));
    let r = save_one(&svc, alpha_animated(&p, stamp));
    assert_eq!(r.status, SaveStatus::Failed);
    assert_eq!(
        r.message,
        "i.gdt was changed by another program just as Apex saved it. Your changes are still in Apex, and the previous version is kept as a backup."
    );
    let backup = r.backup_path.clone().unwrap();
    assert!(r.replaced && text(&backup) == SMALL_GDT);
    assert_eq!(r.detail.as_deref(), Some(backup.to_string_lossy().as_ref()));
    assert_eq!(r.stamp.unwrap().content, ap_gdt::stamp::Stamp::of(b"{\r\n}\r\n"));
    // Nothing is restored automatically.
    assert!(untouched(&p, "{\r\n}\r\n"));
}

#[test]
fn two_files_one_locked_writes_neither() {
    let env = Env::new();
    let (p1, s1) = env.file("i0.gdt", SMALL_GDT);
    let (p2, s2) = env.file("i1.gdt", SMALL_GDT);
    let writer = hold(&p2, true, 0x3);
    let r = env.service().save(&[alpha_animated(&p1, s1), alpha_animated(&p2, s2)]).unwrap();
    drop(writer);
    let statuses: Vec<_> = r.files.iter().map(|f| f.status).collect();
    assert_eq!(statuses, [SaveStatus::NotWritten, SaveStatus::Locked]);
    assert_eq!(r.files[0].message, "i0.gdt wasn't saved because i1.gdt couldn't be.");
    assert!(!r.all_succeeded() && r.saved().count() == 0);
    assert!(untouched(&p1, SMALL_GDT) && untouched(&p2, SMALL_GDT));
}

#[test]
fn a_file_deleted_since_load_is_a_conflict_and_not_recreated() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    fs::remove_file(&p).unwrap();
    let r = save_one(&env.service(), alpha_animated(&p, stamp));
    assert_eq!(r.status, SaveStatus::Conflict);
    assert_eq!(r.message, "i.gdt was deleted or moved since Apex read it.");
    assert!(r.changed_on_disk && !p.exists() && !temp_path(&p).exists());
}

// ── New files, refusals and what the other files get ────────────────────────

#[test]
fn a_new_gdt_is_created_with_its_folder_and_never_overwrites() {
    let env = Env::new();
    let p = env.root.join("source_data").join("brand_new.gdt");
    let n1 = || vec![new_asset("n1", "xmodel", &[("filename", "x.xmodel_bin")])];
    let r = save_one(&env.service(), request(&p, None, n1()));
    assert_eq!(r.status, SaveStatus::Saved);
    assert!(untouched(
        &p,
        "{\r\n\t\"n1\" ( \"xmodel.gdf\" )\r\n\t{\r\n\t\t\"filename\" \"x.xmodel_bin\"\r\n\t}\r\n}\r\n"
    ));
    assert!(r.backup_path.is_none() && r.stamp.is_some() && r.replaced);

    let empty = env.root.join("source_data").join("empty_new.gdt");
    assert_eq!(save_one(&env.service(), request(&empty, None, Vec::new())).status, SaveStatus::Saved);
    assert_eq!(text(&empty), "{\r\n}\r\n");

    let again = save_one(&env.service(), request(&p, None, Vec::new()));
    assert_eq!(again.status, SaveStatus::Conflict);
    assert_eq!(again.message, "brand_new.gdt already exists on disk, so Apex didn't overwrite it with the new GDT.");
    assert!(!again.changed_on_disk && text(&p).contains("n1"));
}

#[test]
fn a_new_file_that_appears_before_its_swap_is_left_alone() {
    let env = Env::new();
    let p = env.root.join("late.gdt");
    let mut svc = env.service();
    svc.hooks.before_swap = Some(Box::new(|path| {
        fs::write(path, "theirs").unwrap();
        Ok(())
    }));
    let r = save_one(&svc, request(&p, None, Vec::new()));
    assert_eq!(r.status, SaveStatus::Conflict);
    assert_eq!(r.message, "late.gdt appeared on disk while Apex was saving, so Apex didn't overwrite it.");
    assert!(!r.changed_on_disk && !r.replaced && untouched(&p, "theirs"));
}

#[test]
fn a_value_a_gdt_cant_hold_is_invalid_and_nothing_is_written() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    let r = save_one(&env.service(), request(&p, Some(stamp), vec![set(SMALL_GDT, "alpha", "type", "a\"b")]));
    assert_eq!(r.status, SaveStatus::Invalid);
    assert!(!r.problems.is_empty() && r.message == r.problems[0], "{:?}", r.problems);
    assert!(untouched(&p, SMALL_GDT) && r.backup_path.is_none());
}

#[test]
fn a_change_on_disk_also_lists_what_cant_be_written() {
    let env = Env::new();
    let (p, stamp) = env.file("i.gdt", SMALL_GDT);
    fs::write(&p, SMALL_GDT.replace("b.xmodel_bin", "b2.xmodel_bin")).unwrap();
    let r = save_one(&env.service(), request(&p, Some(stamp), vec![set(SMALL_GDT, "alpha", "type", "a\"b")]));
    assert_eq!(r.status, SaveStatus::Conflict);
    assert_eq!(r.problems.len(), 1);
}

#[test]
fn an_unchanged_file_is_relabelled_not_written_when_another_fails_before_the_swaps() {
    // C# oddity kept: Abandon turns Unchanged into NotWritten, so the caller doesn't rebase it.
    let env = Env::new();
    let (p1, s1) = env.file("i0.gdt", SMALL_GDT);
    let (p2, s2) = env.file("i1.gdt", SMALL_GDT);
    let same = request(&p1, Some(s1), vec![set(SMALL_GDT, "alpha", "type", "rigid")]);
    let bad = request(&p2, Some(s2), vec![set(SMALL_GDT, "alpha", "type", "a\nb")]);
    let r = env.service().save(&[same, bad]).unwrap();
    assert_eq!(r.files[0].status, SaveStatus::NotWritten);
    assert_eq!(r.files[0].message, "i0.gdt wasn't saved because i1.gdt couldn't be.");
    assert!(r.files[0].stamp.is_some(), "the stamp set when it was found unchanged stays");
    assert_eq!(r.files[1].status, SaveStatus::Invalid);
    assert!(untouched(&p1, SMALL_GDT) && untouched(&p2, SMALL_GDT));
}

#[test]
fn a_file_that_cant_be_staged_writes_nothing_and_removes_the_others_temp_files() {
    let env = Env::new();
    let (p1, s1) = env.file("i0.gdt", SMALL_GDT);
    let (p2, s2) = env.file("i1.gdt", SMALL_GDT);
    // A folder where the temp file goes: create-new can't make the file.
    fs::create_dir(temp_path(&p2)).unwrap();
    let r = env.service().save(&[alpha_animated(&p1, s1), alpha_animated(&p2, s2)]).unwrap();
    let statuses: Vec<_> = r.files.iter().map(|f| f.status).collect();
    assert_eq!(statuses, [SaveStatus::NotWritten, SaveStatus::Failed]);
    assert_eq!(
        r.files[1].message,
        "Apex couldn't prepare i1.gdt for saving (disk full or no access?). Nothing was written."
    );
    assert!(untouched(&p1, SMALL_GDT) && text(&p2) == SMALL_GDT);
    // The first file's backup was taken before the second failed, and stays.
    assert!(r.files[0].backup_path.is_some());
}

#[test]
fn an_unchanged_file_keeps_its_status_when_a_later_swap_fails() {
    // Once swapping has started, only the staged files after the failure become NotWritten.
    let env = Env::new();
    let (p1, s1) = env.file("i0.gdt", SMALL_GDT);
    let (p2, s2) = env.file("i1.gdt", SMALL_GDT);
    let (p3, s3) = env.file("i2.gdt", SMALL_GDT);
    let held = Arc::new(Mutex::new(None));
    let mut svc = env.service();
    svc.hooks.before_swap = Some(holding_hook(&held, Some(p1.clone()), 0x1));
    let same = request(&p2, Some(s2), vec![set(SMALL_GDT, "alpha", "type", "rigid")]);
    let r = svc.save(&[alpha_animated(&p1, s1), same, alpha_animated(&p3, s3)]).unwrap();
    drop(held.lock().unwrap().take());
    let statuses: Vec<_> = r.files.iter().map(|f| f.status).collect();
    assert_eq!(statuses, [SaveStatus::Locked, SaveStatus::Unchanged, SaveStatus::NotWritten]);
    assert_eq!(r.files[2].message, "i2.gdt wasn't saved because i0.gdt couldn't be.");
    assert!(untouched(&p1, SMALL_GDT) && untouched(&p2, SMALL_GDT) && untouched(&p3, SMALL_GDT));
}

// ── Restore and backups (C# BackupChecks) ───────────────────────────────────

#[test]
fn backups_keep_the_newest_ten_and_a_restore_writes_one_back() {
    let env = Env::new();
    let (p, mut stamp) = env.file("b.gdt", SMALL_GDT);
    let svc = env.service();
    let mut versions = Vec::new();
    for i in 0..13 {
        let now = text(&p);
        versions.push(now.clone());
        let edit = set(&now, "beta", "filename", &format!("v{i}.xmodel_bin"));
        let r = save_one(&svc, request(&p, Some(stamp), vec![edit]));
        assert_eq!(r.status, SaveStatus::Saved);
        stamp = r.stamp.unwrap();
    }
    let list = env.store().list(&p);
    assert_eq!(list.len(), 10);
    assert_eq!(text(&list[0]), versions[12]);
    assert_eq!(text(&list[9]), versions[3]);

    let current = fs::read(&p).unwrap();
    let previous = fs::read(&list[0]).unwrap();
    let restore = SaveRequest { replacement: Some(previous.clone()), ..request(&p, Some(stamp), Vec::new()) };
    let r = save_one(&svc, restore);
    assert_eq!(r.status, SaveStatus::Saved);
    assert_eq!(fs::read(&p).unwrap(), previous);
    assert_eq!(fs::read(&env.store().list(&p)[0]).unwrap(), current);
    assert!(r.splice.is_none());
}

#[test]
fn restoring_what_is_already_there_is_unchanged_with_no_stamp() {
    // C# oddity kept: an unchanged splice carries the preflight's stamp, an unchanged restore none.
    let env = Env::new();
    let (p, stamp) = env.file("b.gdt", SMALL_GDT);
    let restore = SaveRequest { replacement: Some(SMALL_GDT.into()), ..request(&p, Some(stamp), Vec::new()) };
    let r = save_one(&env.service(), restore);
    assert_eq!(r.status, SaveStatus::Unchanged);
    assert!(r.stamp.is_none() && r.backup_path.is_none() && untouched(&p, SMALL_GDT));
}

#[test]
fn a_restore_over_a_changed_file_is_a_conflict_with_no_probe() {
    let env = Env::new();
    let (p, stamp) = env.file("b.gdt", SMALL_GDT);
    fs::write(&p, "{\r\n}\r\n").unwrap();
    let restore = SaveRequest { replacement: Some(b"x".to_vec()), ..request(&p, Some(stamp), Vec::new()) };
    let r = save_one(&env.service(), restore);
    assert_eq!(r.status, SaveStatus::Conflict);
    assert!(r.conflicts.is_empty() && r.problems.is_empty() && untouched(&p, "{\r\n}\r\n"));
}

// ── Sidecars (C# ExtensionChecks and HardeningChecks) ───────────────────────

/// A GDT and its sidecar, with the usual edits to both: ar_bar_zm's display name, and a new weapon-tech block.
fn weapon_pair(env: &Env) -> (PathBuf, PathBuf, SaveRequest, SaveRequest) {
    let (p, ps) = env.file("w.gdt", WEAPON_GDT);
    let (s, ss) = env.file("w.gdtx", WEAPON_GDTX);
    let block = new_asset("ar_bar_zm", "weapon-tech", &[("wtEnabled", "1")]);
    let sidecar = SaveRequest { sidecar: true, ..request(&s, Some(ss), vec![block]) };
    let gdt = request(&p, Some(ps), vec![set(WEAPON_GDT, "ar_bar_zm", "displayName", "Bar II")]);
    (p, s, sidecar, gdt)
}

const NEW_BAR_BLOCK: &str = "\t\"ar_bar_zm\" ( \"weapon-tech\" )\r\n\t{\r\n\t\t\"wtEnabled\" \"1\"\r\n\t}\r\n}\r\n";

#[test]
fn a_gdt_and_its_sidecar_are_one_save_both_staged_before_either_swaps() {
    let env = Env::new();
    let (p, s, sidecar, gdt) = weapon_pair(&env);
    let staged = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&staged);
    let (tp, ts) = (temp_path(&p), temp_path(&s));
    let mut svc = env.service();
    svc.hooks.before_swap = Some(Box::new(move |_| {
        seen.lock().unwrap().push(tp.is_file() && ts.is_file());
        Ok(())
    }));
    let r = svc.save(&[sidecar, gdt]).unwrap();
    assert!(r.all_succeeded() && r.saved().count() == 2);
    assert_eq!(staged.lock().unwrap().first(), Some(&true));
    assert!(untouched(&p, &WEAPON_GDT.replace("\"Bar\"", "\"Bar II\"")));
    assert!(text(&s).ends_with(NEW_BAR_BLOCK) && !temp_path(&s).exists());
    assert!(r.files[0].backup_path.as_ref().unwrap().to_string_lossy().ends_with(".gdtx"));
}

#[test]
fn a_locked_sidecar_writes_neither_file() {
    let env = Env::new();
    let (p, s, sidecar, gdt) = weapon_pair(&env);
    let writer = hold(&s, true, 0x3);
    let r = env.service().save(&[sidecar, gdt]).unwrap();
    drop(writer);
    let statuses: Vec<_> = r.files.iter().map(|f| f.status).collect();
    assert_eq!(statuses, [SaveStatus::Locked, SaveStatus::NotWritten]);
    assert_eq!(r.files[1].message, "w.gdt wasn't saved because w.gdtx couldn't be.");
    assert!(untouched(&p, WEAPON_GDT) && untouched(&s, WEAPON_GDTX));
}

#[test]
fn a_sidecar_that_cant_be_replaced_stops_its_gdt() {
    // A reader without delete sharing (an editor, an indexer) makes the replace fail after the lock let go.
    let env = Env::new();
    let (p, s, sidecar, gdt) = weapon_pair(&env);
    let held = Arc::new(Mutex::new(None));
    let mut svc = env.service();
    svc.hooks.before_swap = Some(holding_hook(&held, Some(s.clone()), 0x3));
    let r = svc.save(&[sidecar, gdt]).unwrap();
    drop(held.lock().unwrap().take());
    let statuses: Vec<_> = r.files.iter().map(|f| f.status).collect();
    assert_eq!(statuses, [SaveStatus::Locked, SaveStatus::NotWritten]);
    assert!(untouched(&p, WEAPON_GDT) && untouched(&s, WEAPON_GDTX), "the staged GDT is deleted too");
}

#[test]
fn a_gdt_that_cant_be_replaced_leaves_its_sidecar_saved() {
    let env = Env::new();
    let (p, s, sidecar, gdt) = weapon_pair(&env);
    let held = Arc::new(Mutex::new(None));
    let mut svc = env.service();
    svc.hooks.before_swap = Some(holding_hook(&held, Some(p.clone()), 0x3));
    let r = svc.save(&[sidecar, gdt]).unwrap();
    drop(held.lock().unwrap().take());
    let statuses: Vec<_> = r.files.iter().map(|f| f.status).collect();
    assert_eq!(statuses, [SaveStatus::Saved, SaveStatus::Locked]);
    assert!(untouched(&p, WEAPON_GDT) && text(&s).ends_with(NEW_BAR_BLOCK));
}

#[test]
fn a_sidecar_failing_its_check_after_the_swap_stops_its_gdt() {
    let env = Env::new();
    let (p, s, sidecar, gdt) = weapon_pair(&env);
    let mut svc = env.service();
    let only = s.clone();
    svc.hooks.after_swap = Some(Box::new(move |path| {
        if path == only {
            let mut bytes = fs::read(path).unwrap();
            bytes.extend_from_slice(b"\r\n");
            fs::write(path, bytes).unwrap();
        }
        Ok(())
    }));
    let r = svc.save(&[sidecar, gdt]).unwrap();
    let statuses: Vec<_> = r.files.iter().map(|f| f.status).collect();
    assert_eq!(statuses, [SaveStatus::Failed, SaveStatus::NotWritten]);
    assert_eq!(r.files[1].message, "w.gdt wasn't saved because w.gdtx couldn't be.");
    assert!(untouched(&p, WEAPON_GDT));
}

#[test]
fn a_new_sidecar_never_overwrites_one_another_program_wrote() {
    let env = Env::new();
    let (s, _) = env.file("w.gdtx", WEAPON_GDTX);
    let block = new_asset("ar_foo_zm", "weapon-tech", &[("wtKick1", "1")]);
    let r = save_one(&env.service(), SaveRequest { sidecar: true, ..request(&s, None, vec![block]) });
    assert_eq!(r.status, SaveStatus::Conflict);
    assert_eq!(r.message, "w.gdtx already exists on disk, so Apex didn't overwrite it with the new extension data.");
    assert!(r.changed_on_disk && untouched(&s, WEAPON_GDTX));
}

#[test]
fn a_new_sidecar_with_nothing_in_it_is_never_created() {
    let env = Env::new();
    let s = env.root.join("w.gdtx");
    let r = save_one(&env.service(), SaveRequest { sidecar: true, ..request(&s, None, Vec::new()) });
    assert_eq!(r.status, SaveStatus::Unchanged);
    assert!(r.stamp.is_none() && !s.exists() && !temp_path(&s).exists());
}

#[test]
fn clearing_the_last_block_removes_the_sidecar_after_backing_it_up() {
    let env = Env::new();
    let (s, ss) = env.file("w.gdtx", WEAPON_GDTX);
    let r = save_one(&env.service(), SaveRequest { sidecar: true, ..request(&s, Some(ss), delete_all(WEAPON_GDTX)) });
    assert_eq!(r.status, SaveStatus::Saved);
    assert_eq!(r.message, "Removed w.gdtx: it has no extension data left.");
    assert!(r.removed && r.replaced && r.stamp.is_none());
    assert!(!s.exists() && !temp_path(&s).exists());
    let backups = env.store().list(&s);
    assert_eq!(backups.len(), 1);
    assert_eq!(text(&backups[0]), WEAPON_GDTX);
    assert!(backups[0].to_string_lossy().ends_with(".gdtx"));
    let folder = backups[0].parent().unwrap().file_name().unwrap().to_string_lossy().into_owned();
    assert!(folder.starts_with("w.gdtx-"), "{folder}");
}

/// A one-block sidecar and the request that removes it.
fn removal(env: &Env) -> (PathBuf, SaveRequest) {
    let (s, ss) = env.file("w.gdtx", ONE_BLOCK_GDTX);
    let req = SaveRequest { sidecar: true, ..request(&s, Some(ss), delete_all(ONE_BLOCK_GDTX)) };
    (s, req)
}

#[test]
fn a_file_written_in_the_removals_swap_window_is_kept_and_reported() {
    let env = Env::new();
    let (s, req) = removal(&env);
    let mut svc = env.service();
    svc.hooks.after_swap = Some(Box::new(|path| {
        fs::write(path, "{\r\n}\r\n").unwrap();
        Ok(())
    }));
    let r = save_one(&svc, req);
    assert_eq!(r.status, SaveStatus::Failed);
    assert_eq!(
        r.message,
        "Another program wrote w.gdtx just as Apex removed it. Your changes are still in Apex, and the previous version is kept as a backup."
    );
    assert!(!r.removed && r.stamp.is_some() && untouched(&s, "{\r\n}\r\n"));
    assert_eq!(text(r.backup_path.as_ref().unwrap()), ONE_BLOCK_GDTX);
}

#[test]
fn a_file_changed_while_moved_aside_is_put_back() {
    let env = Env::new();
    let (s, req) = removal(&env);
    let changed = ONE_BLOCK_GDTX.replace("\"1\"", "\"2\"");
    let mut svc = env.service();
    let write = changed.clone();
    svc.hooks.after_swap = Some(Box::new(move |path| {
        fs::write(temp_path(path), &write).unwrap();
        Ok(())
    }));
    let r = save_one(&svc, req);
    assert_eq!(r.status, SaveStatus::Failed);
    assert_eq!(
        r.message,
        "w.gdtx was changed by another program just as Apex removed it, so Apex put it back. Your changes are still in Apex."
    );
    assert!(!r.removed && !r.replaced && untouched(&s, &changed));
    assert_eq!(r.stamp.unwrap().content, ap_gdt::stamp::Stamp::of(changed.as_bytes()));
}

#[test]
fn a_sidecar_deleted_just_before_its_removal_is_a_conflict() {
    let env = Env::new();
    let (s, req) = removal(&env);
    // Held through the first attempt (Apex's own lock is still held before the swap, so nothing can delete it yet),
    // then deleted while the swap waits to retry.
    let held = Arc::new(Mutex::new(None));
    let mut svc = env.service();
    svc.hooks.before_swap = Some(holding_hook(&held, None, 0x3));
    let (release, gone) = (Arc::clone(&held), s.clone());
    env.clock.on_wait(move |_| {
        if release.lock().unwrap().take().is_some() {
            fs::remove_file(&gone).unwrap();
        }
    });
    let r = save_one(&svc, req);
    assert_eq!(r.status, SaveStatus::Conflict);
    assert_eq!(r.message, "w.gdtx was deleted or moved while Apex was saving.");
    assert_eq!(env.clock.waits().len(), 1);
    assert!(r.changed_on_disk && !r.replaced && !s.exists());
}

#[test]
fn a_removal_killed_after_the_move_aside_is_put_back_on_load() {
    let env = Env::new();
    let (s, req) = removal(&env);
    let mut svc = env.service();
    svc.hooks.after_swap = Some(Box::new(|_| Err(Interrupted)));
    assert!(matches!(svc.save(&[req]), Err(SaveError::Interrupted(_))));
    assert!(!s.exists() && temp_path(&s).is_file());

    // A guard that doesn't allow the folder leaves it as it is.
    let elsewhere = tempfile::tempdir().unwrap();
    assert!(!recover_removed_sidecar(&s, &WriteGuard::new(Some(&elsewhere.path().to_string_lossy()))));
    assert!(!s.exists());

    assert!(recover_removed_sidecar(&s, &env.guard()));
    assert!(untouched(&s, ONE_BLOCK_GDTX));
    assert!(!recover_removed_sidecar(&s, &env.guard()), "nothing to put back");

    // Both there: the .gdtx is kept and the temp file left for the next save.
    fs::write(temp_path(&s), "{\r\n}\r\n").unwrap();
    assert!(!recover_removed_sidecar(&s, &env.guard()));
    assert_eq!(text(&s), ONE_BLOCK_GDTX);
    assert!(temp_path(&s).is_file());
}

#[test]
fn a_sidecar_edit_changes_only_its_value_and_a_conflict_lists_the_key() {
    let env = Env::new();
    let (s, ss) = env.file("w.gdtx", WEAPON_GDTX);
    let edit = || set_nth(WEAPON_GDTX, "ar_foo_zm", 0, "wtKick1", Some("0.7"));
    let external = WEAPON_GDTX.replace("\"wtKick1\" \"0.5\"", "\"wtKick1\" \"0.6\"");
    fs::write(&s, &external).unwrap();
    let r = save_one(&env.service(), SaveRequest { sidecar: true, ..request(&s, Some(ss), vec![edit()]) });
    assert_eq!(r.status, SaveStatus::Conflict);
    let k = &r.conflicts[0].keys[0];
    assert_eq!((k.was.as_deref(), k.on_disk.as_deref(), k.mine.as_deref()), (Some("0.5"), Some("0.6"), Some("0.7")));
    assert!(untouched(&s, &external));

    fs::write(&s, WEAPON_GDTX).unwrap();
    let r = save_one(&env.service(), SaveRequest { sidecar: true, ..request(&s, Some(ss), vec![edit()]) });
    assert_eq!(r.status, SaveStatus::Saved);
    assert!(untouched(&s, &WEAPON_GDTX.replace("\"wtKick1\" \"0.5\"", "\"wtKick1\" \"0.7\"")));
}

// ── Fixed from C#: ReplaceFileW moved the original away (1176) ─────────────

#[test]
fn ap_save_fix_1176_a_replace_that_moved_the_original_away_still_saves() {
    let env = Env::new();
    let (p, stamp) = env.file("r.gdt", SMALL_GDT);
    let aside = env.root.join("moved-away.gdt");
    let mut svc = env.service();
    let to = aside.clone();
    svc.hooks.replace_file = Some(Box::new(move |target, _staged| {
        fs::rename(target, &to)?;
        Err(std::io::Error::from_raw_os_error(1176))
    }));
    let r = save_one(&svc, request(&p, Some(stamp), vec![set(SMALL_GDT, "alpha", "type", "animated")]));
    assert_eq!(r.status, SaveStatus::Saved, "{}", r.message);
    assert!(text(&p).contains("\"animated\"") && !temp_path(&p).exists());
    assert!(r.backup_path.as_ref().is_some_and(|b| b.exists()));
}

#[test]
fn ap_save_fix_1176_never_deletes_the_staged_file_while_the_target_is_missing() {
    let env = Env::new();
    let (p, stamp) = env.file("r.gdt", SMALL_GDT);
    let clock = FakeClock::new();
    let mut svc = env.service().with_waiter(clock.clone());
    let held: Arc<Mutex<Option<File>>> = Arc::new(Mutex::new(None));
    let hold = held.clone();
    svc.hooks.replace_file = Some(Box::new(move |target, staged| {
        if target.exists() {
            fs::remove_file(target)?;
        }
        // Another program holds the staged file with no sharing, so it can't be moved into place either.
        let mut slot = hold.lock().unwrap();
        if slot.is_none() {
            *slot = Some(OpenOptions::new().read(true).share_mode(0).open(staged)?);
        }
        Err(std::io::Error::from_raw_os_error(1176))
    }));
    let r = save_one(&svc, request(&p, Some(stamp), vec![set(SMALL_GDT, "alpha", "type", "animated")]));
    assert_eq!(r.status, SaveStatus::Failed, "{}", r.message);
    assert!(r.message.contains("moved the old version away"), "{}", r.message);
    drop(held.lock().unwrap().take());
    let staged = temp_path(&p);
    assert!(staged.exists() && fs::read_to_string(&staged).unwrap().contains("\"animated\""));
    assert!(r.backup_path.as_ref().is_some_and(|b| fs::read_to_string(b).unwrap() == SMALL_GDT));
}
