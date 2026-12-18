//! Tests for the session journal, named after the AP-SESS rows of docs/rust/parity.md. Everything runs in temp
//! folders; nothing here touches `%LOCALAPPDATA%\Apex` or an install.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use super::journal::encode_frame_for_tests;
use super::*;

// ── helpers ────────────────────────────────────────────────────────────────

/// Lets `d` pass without `thread::sleep`: waits on a channel nobody sends to.
fn pause(d: Duration) {
    let (_keep, rx) = mpsc::channel::<()>();
    rx.recv_timeout(d).ok();
}

/// Polls `condition` until it holds or `timeout` passes.
fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if condition() {
            return true;
        }
        if start.elapsed() >= timeout {
            return false;
        }
        pause(Duration::from_millis(5));
    }
}

/// CRC-32 (IEEE) written out bit by bit as the C# `Crc32` class does, so the frames below don't lean on the crate the
/// port itself uses.
fn crc32_reference(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
        }
    }
    !crc
}

/// A frame built by hand from the format in the parity rows.
fn frame(payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0x41, 0x4A, 0x5E, 0xA7];
    out.extend_from_slice(&i32::try_from(payload.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&crc32_reference(payload).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn text_entry(op: &str, name: &str) -> JournalEntry {
    JournalEntry { gdt: Some("mp_weapons.gdt".into()), name: Some(name.into()), ..JournalEntry::new(op) }
}

fn set_entry(name: &str, new: &str) -> JournalEntry {
    JournalEntry {
        changes: Some(vec![JournalChange { key: "damage".into(), old: Some("10".into()), new: Some(new.into()) }]),
        ..text_entry(OP_SET, name)
    }
}

/// One of every op, each with the fields its C# producer fills.
fn every_op() -> Vec<JournalEntry> {
    let props: OrderedMap<String> = [("zebra", "1"), ("alpha", "2"), ("mid", "")].into_iter().collect();
    let inner: OrderedMap<String> = [("k2", "v2"), ("k1", "v1")].into_iter().collect();
    let xprops: OrderedMap<OrderedMap<String>> = [("ext.b", inner.clone()), ("ext.a", inner)].into_iter().collect();
    vec![
        JournalEntry::head("live-7b15bd96c1fd"),
        JournalEntry { gdt: Some("new.gdt".into()), ..JournalEntry::new(OP_GDT) },
        JournalEntry {
            type_: Some("weapon".into()),
            parent: Some("base".into()),
            from: Some("ar_old".into()),
            props: Some(props.clone()),
            extension_props: Some(xprops.clone()),
            ..text_entry(OP_ADD, "ar_new")
        },
        JournalEntry { to: Some("ar_renamed".into()), ..text_entry(OP_REN, "ar_new") },
        text_entry(OP_DEL, "ar_old"),
        JournalEntry { to: Some("other.gdt".into()), extension_props: Some(xprops), ..text_entry(OP_MOV, "ar_new") },
        JournalEntry { parent: Some("base".into()), props: Some(props), ..text_entry(OP_FLAT, "ar_new") },
        JournalEntry {
            changes: Some(vec![
                JournalChange { key: "damage".into(), old: Some("10".into()), new: Some("12".into()) },
                JournalChange { key: "added".into(), old: None, new: Some("1".into()) },
                JournalChange { key: "gone".into(), old: Some("x".into()), new: None },
            ]),
            ..text_entry(OP_SET, "ar_new")
        },
        JournalEntry {
            type_: Some("bo3.ext".into()),
            changes: Some(vec![JournalChange { key: "k".into(), old: None, new: Some("v".into()) }]),
            ..text_entry(OP_XSET, "ar_new")
        },
        JournalEntry {
            tabs: Some(vec![
                JournalTab { gdt: "mp_weapons.gdt".into(), name: "ar_new".into(), preview: false },
                JournalTab { gdt: "other.gdt".into(), name: "x".into(), preview: true },
            ]),
            active: Some(1),
            ..JournalEntry::new(OP_TABS)
        },
        JournalEntry {
            type_: Some("smg".into()),
            from: Some("ar".into()),
            keep: Some(true),
            ..text_entry(OP_CLS, "ar_new")
        },
        JournalEntry::bye(),
    ]
}

fn journal_path(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

fn open_in(dir: &Path, delay_ms: u64) -> (SessionJournal, ReadResult) {
    match SessionJournal::open_with(dir, JournalOptions { delay: Duration::from_millis(delay_ms) }) {
        Ok(opened) => opened,
        Err(e) => unreachable!("journal should open in {}: {e}", dir.display()),
    }
}

fn read_back(dir: &Path) -> ReadResult {
    SessionJournal::read(&journal_path(dir)).unwrap_or_default()
}

fn ops(read: &ReadResult) -> Vec<&str> {
    read.entries.iter().map(|e| e.op.as_str()).collect()
}

// ── AP-SESS-01: location and key ───────────────────────────────────────────

#[test]
fn ap_sess_01_key_is_mock_without_an_install() {
    assert_eq!(key_for(None), "mock");
}

#[cfg(windows)]
#[test]
fn ap_sess_01_key_hashes_the_lowercased_path_without_trailing_slashes() {
    // sha256("j:\steam\common\call of duty black ops iii")[..6], computed outside this crate.
    let want = "live-7b15bd96c1fd";
    for spelling in [
        r"J:\Steam\Common\Call of Duty Black Ops III",
        r"J:\Steam\Common\Call of Duty Black Ops III\",
        r"j:/STEAM/common/Call Of Duty Black Ops III/",
        r"J:\Steam\Common\Other\..\Call of Duty Black Ops III\\",
    ] {
        assert_eq!(key_for(Some(Path::new(spelling))), want, "{spelling}");
    }
    assert_ne!(key_for(Some(Path::new(r"J:\Steam\Common\Another"))), want);
}

#[test]
fn ap_sess_01_env_override_wins_over_everything() {
    let env = SessionEnv {
        session_dir: Some(PathBuf::from("over")),
        force_mock: true,
        local_app_data: Some(PathBuf::from("local")),
    };
    assert_eq!(env.root(), Some(PathBuf::from("over")));
}

#[test]
fn ap_sess_01_force_mock_without_a_folder_disables_the_journal() {
    let env = SessionEnv { force_mock: true, local_app_data: Some(PathBuf::from("local")), ..SessionEnv::default() };
    assert_eq!(env.root(), None);
}

#[test]
fn ap_sess_01_default_root_is_under_local_app_data() {
    let env = SessionEnv { local_app_data: Some(PathBuf::from("local")), ..SessionEnv::default() };
    assert_eq!(env.root_named("Apex"), Some(Path::new("local").join("Apex").join("session")));
    assert_eq!(env.root_named("Apex-dev"), Some(Path::new("local").join("Apex-dev").join("session")));
    assert_eq!(env.root(), env.root_named(crate::settings::APP_FOLDER), "a test build is a dev build");
    let over = SessionEnv { session_dir: Some(PathBuf::from("over")), ..env.clone() };
    assert_eq!(over.root_named("Apex"), Some(PathBuf::from("over")));
    assert_eq!(over.root_named("Apex-dev"), Some(PathBuf::from("over")));
    assert_eq!(journal_dir(Path::new("r"), "mock"), Path::new("r").join("mock"));
    assert_eq!(SessionEnv::default().root(), None);
}

// ── AP-SESS-02: frame format ───────────────────────────────────────────────

#[test]
fn ap_sess_02_crc32_matches_the_ieee_check_value() {
    assert_eq!(crc32_reference(b"123456789"), 0xCBF4_3926);
    assert_eq!(crc32fast::hash(b"123456789"), 0xCBF4_3926);
}

#[test]
fn ap_sess_02_frame_layout_matches_a_hand_built_frame() {
    let entry = JournalEntry::bye();
    let ours = encode_frame_for_tests(&entry, MAX_RECORD).unwrap_or_default();
    let mut want = vec![0x41, 0x4A, 0x5E, 0xA7, 12, 0, 0, 0];
    want.extend_from_slice(&crc32_reference(br#"{"op":"bye"}"#).to_le_bytes());
    want.extend_from_slice(br#"{"op":"bye"}"#);
    assert_eq!(ours, want);
    assert_eq!(frame(br#"{"op":"bye"}"#), want);
}

#[test]
fn ap_sess_02_crc_failure_resyncs_on_the_next_magic() {
    let a = frame(br#"{"op":"gdt","gdt":"a.gdt"}"#);
    let mut b = frame(br#"{"op":"gdt","gdt":"b.gdt"}"#);
    let c = frame(br#"{"op":"gdt","gdt":"c.gdt"}"#);
    let last = b.len() - 2;
    b[last] ^= 0xFF;
    let data = [a, b, c].concat();
    let read = parse(&data);
    assert_eq!(read.entries.iter().filter_map(|e| e.gdt.as_deref()).collect::<Vec<_>>(), ["a.gdt", "c.gdt"]);
    assert_eq!(read.damaged_regions, 1);
    assert_eq!(read.valid_length, data.len() as u64);
}

#[test]
fn ap_sess_02_two_separate_damaged_runs_count_twice() {
    let a = frame(br#"{"op":"gdt"}"#);
    let data = [vec![1, 2, 3], a.clone(), vec![9; 20], a.clone(), vec![7, 7]].concat();
    let read = parse(&data);
    assert_eq!(read.entries.len(), 2);
    assert_eq!(read.damaged_regions, 3);
    assert_eq!(read.valid_length, (3 + a.len() + 20 + a.len()) as u64);
}

#[test]
fn ap_sess_02_a_length_past_the_end_or_negative_is_damage() {
    let a = frame(br#"{"op":"gdt"}"#);
    let mut past = frame(br#"{"op":"del"}"#);
    past[4..8].copy_from_slice(&1000i32.to_le_bytes());
    let mut negative = frame(br#"{"op":"del"}"#);
    negative[4..8].copy_from_slice(&(-5i32).to_le_bytes());
    let data = [a.clone(), past, negative, a].concat();
    let read = parse(&data);
    assert_eq!(ops(&read), ["gdt", "gdt"]);
    assert_eq!(read.damaged_regions, 1);
}

#[test]
fn ap_sess_02_a_payload_over_the_limit_is_damage() {
    let mut over = frame(br#"{"op":"del"}"#);
    over[4..8].copy_from_slice(&i32::try_from(MAX_RECORD + 1).unwrap_or(i32::MAX).to_le_bytes());
    assert!(parse(&over).entries.is_empty());
}

#[test]
fn ap_sess_02_valid_checksum_but_not_a_record_is_damage() {
    let data = [frame(b"null"), frame(b"[1,2]"), frame(&[0xFF, 0xFE]), frame(br#"{"op":"bye"}"#)].concat();
    let read = parse(&data);
    assert_eq!(ops(&read), ["bye"]);
    assert_eq!(read.damaged_regions, 1);
}

#[test]
fn ap_sess_02_a_tail_shorter_than_a_header_is_one_damaged_region() {
    let a = frame(br#"{"op":"gdt"}"#);
    let data = [a.clone(), vec![0x41, 0x4A, 0x5E]].concat();
    let read = parse(&data);
    assert_eq!((read.entries.len(), read.damaged_regions, read.valid_length), (1, 1, a.len() as u64));
    assert_eq!(parse(&[]), ReadResult::default());
}

#[test]
fn ap_sess_02_torn_tail_is_truncated_on_open_and_appends_follow_the_last_good_record() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let a = frame(br#"{"op":"head","v":1,"env":"mock"}"#);
    let b = frame(br#"{"op":"gdt","gdt":"b.gdt"}"#);
    let c = frame(br#"{"op":"gdt","gdt":"c.gdt"}"#);
    let good = [a, b].concat();
    fs::write(journal_path(dir.path()), [good.clone(), c[..c.len() - 5].to_vec()].concat()).ok();

    let (journal, previous) = open_in(dir.path(), 20);
    assert_eq!(ops(&previous), ["head", "gdt"]);
    assert_eq!(previous.damaged_regions, 1);
    assert!(!previous.ended_cleanly());
    assert!(journal.flush(Duration::from_secs(2)));
    assert_eq!(fs::metadata(journal_path(dir.path())).map(|m| m.len()).ok(), Some(good.len() as u64));

    journal.append(vec![text_entry(OP_DEL, "x")]);
    assert!(journal.close());
    drop(journal);
    let after = read_back(dir.path());
    assert_eq!(ops(&after), ["head", "gdt", "del", "bye"]);
    assert_eq!(after.damaged_regions, 0);
}

#[test]
fn ap_sess_02_damage_in_the_middle_stays_until_a_rewrite_drops_it() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let a = frame(br#"{"op":"gdt","gdt":"a.gdt"}"#);
    let mut b = frame(br#"{"op":"gdt","gdt":"b.gdt"}"#);
    b[HEADER_BYTE] ^= 0x55;
    let c = frame(br#"{"op":"gdt","gdt":"c.gdt"}"#);
    let all = [a, b, c].concat();
    fs::write(journal_path(dir.path()), &all).ok();
    let (journal, previous) = open_in(dir.path(), 20);
    assert_eq!((previous.entries.len(), previous.damaged_regions), (2, 1));
    assert!(journal.flush(Duration::from_secs(2)));
    assert_eq!(fs::metadata(journal_path(dir.path())).map(|m| m.len()).ok(), Some(all.len() as u64));
    journal.rewrite(previous.entries.clone());
    assert!(journal.flush(Duration::from_secs(2)));
    drop(journal);
    let after = read_back(dir.path());
    assert_eq!((after.entries.len(), after.damaged_regions), (2, 0));
}

/// A byte inside the second frame's payload, past its 12-byte header.
const HEADER_BYTE: usize = 12 + 3;

// ── AP-SESS-03: a second opener ────────────────────────────────────────────

#[cfg(windows)]
#[test]
fn ap_sess_03_a_second_opener_is_refused_with_the_other_window_message() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (first, _) = open_in(dir.path(), 20);
    match SessionJournal::open(dir.path()) {
        Err(e @ OpenError::InUse(_)) => assert_eq!(
            e.to_string(),
            "Another Apex window has this install's session open, so changes made here aren't kept after closing."
        ),
        other => unreachable!("expected a sharing violation, got {:?}", other.map(|_| ())),
    }
    // The first window is unharmed, and the second can have it once the first lets go.
    first.append(vec![JournalEntry::head("mock")]);
    assert!(first.flush(Duration::from_secs(2)));
    drop(first);
    let (second, previous) = open_in(dir.path(), 20);
    assert_eq!(ops(&previous), ["head"]);
    drop(second);
}

#[test]
fn ap_sess_03_an_unwritable_folder_is_an_io_error_not_in_use() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let blocker = dir.path().join("file");
    fs::write(&blocker, b"x").ok();
    // A folder cannot be created beneath a file.
    assert!(matches!(SessionJournal::open(&blocker.join("sub")), Err(OpenError::Io(_))));
}

// ── AP-SESS-04: the writer ─────────────────────────────────────────────────

#[test]
fn ap_sess_04_queued_records_land_in_order_from_one_writer() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 20);
    for i in 0..200 {
        journal.append(vec![text_entry(OP_ADD, &format!("a{i}")), text_entry(OP_DEL, &format!("a{i}"))]);
    }
    assert!(journal.flush(Duration::from_secs(5)));
    let read = read_back(dir.path());
    assert_eq!(read.entries.len(), 400);
    for i in 0..200 {
        assert_eq!(read.entries[2 * i].name.as_deref(), Some(format!("a{i}").as_str()));
        assert_eq!(read.entries[2 * i + 1].op, OP_DEL);
    }
    assert_eq!(journal.length(), fs::metadata(journal_path(dir.path())).map(|m| m.len()).unwrap_or(0));
}

#[test]
fn ap_sess_04_append_from_other_threads_never_blocks_or_interleaves_a_frame() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 20);
    let journal = Arc::new(journal);
    let workers: Vec<_> = (0..4)
        .map(|t| {
            let journal = Arc::clone(&journal);
            std::thread::spawn(move || {
                for i in 0..50 {
                    journal.append(vec![text_entry(OP_ADD, &format!("t{t}-{i}"))]);
                }
            })
        })
        .collect();
    for w in workers {
        w.join().ok();
    }
    assert!(journal.flush(Duration::from_secs(5)));
    let read = read_back(dir.path());
    assert_eq!((read.entries.len(), read.damaged_regions), (200, 0));
}

#[test]
fn ap_sess_04_rewrite_goes_through_a_temp_file_and_appends_continue_after_it() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 20);
    journal.append(vec![text_entry(OP_ADD, "old1"), text_entry(OP_ADD, "old2")]);
    journal.rewrite(vec![JournalEntry::head("mock"), JournalEntry::new(OP_TABS)]);
    journal.append(vec![text_entry(OP_DEL, "after")]);
    assert!(journal.flush(Duration::from_secs(2)));
    let read = read_back(dir.path());
    assert_eq!(ops(&read), ["head", "tabs", "del"]);
    assert!(!dir.path().join("journal.bin.tmp").exists());
    assert!(journal.is_healthy());
}

#[test]
fn ap_sess_04_a_rewrite_that_cannot_write_its_temp_leaves_the_journal_as_it_was() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 20);
    let failures = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&failures);
    journal.on_write_failed(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    journal.append(vec![text_entry(OP_ADD, "keep")]);
    assert!(journal.flush(Duration::from_secs(2)));
    // A folder where the temp file goes.
    fs::create_dir(dir.path().join("journal.bin.tmp")).ok();
    journal.rewrite(vec![JournalEntry::head("mock")]);
    journal.rewrite(vec![JournalEntry::head("mock")]);
    assert!(!journal.flush(Duration::from_secs(2)), "a failed write makes the flush report it");
    journal.append(vec![text_entry(OP_DEL, "still")]);
    journal.flush(Duration::from_secs(2));
    assert_eq!(ops(&read_back(dir.path())), ["add", "del"]);
    assert!(!journal.is_healthy());
    assert!(journal.last_error().is_some());
    assert_eq!(failures.load(Ordering::SeqCst), 1, "the hook runs for the first failure only");
}

#[test]
fn ap_sess_10_a_hook_set_after_a_failure_still_hears_about_it() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 20);
    fs::create_dir(dir.path().join("journal.bin.tmp")).ok();
    journal.rewrite(Vec::new());
    assert!(!journal.flush(Duration::from_secs(2)));
    let heard = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&heard);
    journal.on_write_failed(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(heard.load(Ordering::SeqCst), 1);
}

#[cfg(windows)]
#[test]
fn ap_sess_fix_a_failed_rewrite_move_keeps_the_journal_writable() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 20);
    journal.append(vec![text_entry(OP_ADD, "before")]);
    assert!(journal.flush(Duration::from_secs(2)));

    // Something (an indexer, a scanner) holds the journal without allowing it to be replaced.
    let holder = fs::OpenOptions::new().read(true).share_mode(3).open(journal_path(dir.path()));
    assert!(holder.is_ok());
    journal.rewrite(vec![JournalEntry::head("mock")]);
    assert!(!journal.flush(Duration::from_secs(2)), "the move failed, and says so");
    assert!(!dir.path().join("journal.bin.tmp").exists(), "the temp file is cleaned up");
    drop(holder);

    // 0.4.4 had disposed its stream by now and every later write failed; the port reopens the file.
    journal.append(vec![text_entry(OP_DEL, "after")]);
    journal.flush(Duration::from_secs(2));
    assert_eq!(ops(&read_back(dir.path())), ["add", "del"]);
}

#[test]
fn ap_sess_fix_an_oversize_record_is_refused_not_written_unreadable() {
    assert!(encode_frame_for_tests(&text_entry(OP_ADD, "0123456789"), 10).is_err());
    assert!(encode_frame_for_tests(&JournalEntry::bye(), 12).is_ok());

    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 20);
    let huge = text_entry(OP_ADD, &"a".repeat(MAX_RECORD + 1));
    journal.append(vec![text_entry(OP_ADD, "first"), huge, text_entry(OP_ADD, "last")]);
    assert!(!journal.flush(Duration::from_secs(10)), "the unwritable record is reported");
    let names: Vec<_> = read_back(dir.path()).entries.iter().filter_map(|e| e.name.clone()).collect();
    assert_eq!(names, ["first", "last"]);
    assert_eq!(read_back(dir.path()).damaged_regions, 0);
}

// ── AP-SESS-05: the 250 ms landing and compaction ──────────────────────────

#[test]
fn ap_sess_05_the_default_delay_is_250_ms() {
    assert_eq!(JournalOptions::default().delay, Duration::from_millis(250));
    assert_eq!(WRITE_DELAY, Duration::from_millis(250));
    assert_eq!(COMPACT_ABOVE, 8 * 1024 * 1024);
}

#[test]
fn ap_sess_05_a_deferred_entry_lands_after_the_delay_and_not_before() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 400);
    let start = Instant::now();
    journal.append_deferred(vec![set_entry("ar", "11")]);
    pause(Duration::from_millis(60));
    assert!(read_back(dir.path()).entries.is_empty(), "nothing is written before the deadline");
    assert!(wait_until(Duration::from_secs(5), || !read_back(dir.path()).entries.is_empty()));
    let landed = start.elapsed();
    assert!(landed >= Duration::from_millis(300), "landed after {landed:?}");
    assert!(landed < Duration::from_millis(3000), "landed after {landed:?}");
}

#[test]
fn ap_sess_05_the_timer_is_not_restarted_by_later_edits() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 300);
    let start = Instant::now();
    let mut landed = None;
    // A scrub: a new edit every 40 ms for 2 s. A restarting timer would write nothing until it stopped.
    for i in 0..50 {
        journal.append_deferred(vec![set_entry(&format!("asset{i}"), &i.to_string())]);
        pause(Duration::from_millis(40));
        if landed.is_none() && !read_back(dir.path()).entries.is_empty() {
            landed = Some(start.elapsed());
        }
    }
    let landed = landed.unwrap_or(Duration::MAX);
    assert!(landed < Duration::from_millis(1800), "first write after {landed:?}");
    assert!(journal.flush(Duration::from_secs(2)));
    assert_eq!(read_back(dir.path()).entries.len(), 50);
}

#[test]
fn ap_sess_05_a_newer_set_or_tabs_replaces_the_one_waiting() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 60_000);
    let tabs = |active| JournalEntry { active: Some(active), tabs: Some(Vec::new()), ..JournalEntry::new(OP_TABS) };
    journal.append_deferred(vec![set_entry("ar", "11"), tabs(0), set_entry("other", "1")]);
    journal.append_deferred(vec![set_entry("ar", "12"), tabs(1)]);
    assert!(journal.flush(Duration::from_secs(2)), "a flush writes what is waiting at once");
    let read = read_back(dir.path());
    assert_eq!(ops(&read), ["set", "tabs", "set"]);
    assert_eq!(read.entries[0].changes.as_ref().and_then(|c| c[0].new.as_deref()), Some("12"));
    assert_eq!(read.entries[1].active, Some(1));
    assert_eq!(read.entries[2].name.as_deref(), Some("other"));
}

#[test]
fn ap_sess_05_a_structural_op_writes_waiting_edits_first_so_file_order_is_edit_order() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 60_000);
    journal.append_deferred(vec![set_entry("ar", "11")]);
    journal.append(vec![text_entry(OP_REN, "ar")]);
    journal.append_deferred(vec![set_entry("ar2", "1")]);
    assert!(journal.flush(Duration::from_secs(2)));
    let read = read_back(dir.path());
    assert_eq!((ops(&read), read.entries[2].name.as_deref()), (vec!["set", "ren", "set"], Some("ar2")));
}

#[test]
fn ap_sess_05_dropping_the_journal_writes_what_was_still_waiting() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 60_000);
    journal.append_deferred(vec![set_entry("ar", "11")]);
    drop(journal);
    assert_eq!(ops(&read_back(dir.path())), ["set"]);
}

#[test]
fn ap_sess_05_compaction_runs_only_past_8_mib() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 20);
    journal.append(vec![JournalEntry::head("mock")]);
    assert!(journal.flush(Duration::from_secs(2)));
    let built = AtomicUsize::new(0);
    assert!(!journal.compact_if_needed(|| {
        built.fetch_add(1, Ordering::SeqCst);
        Vec::new()
    }));
    assert_eq!(built.load(Ordering::SeqCst), 0, "the session isn't rebuilt unless it will be written");

    let big = JournalEntry { env: Some("x".repeat(9 * 1024 * 1024)), ..JournalEntry::new(OP_HEAD) };
    journal.append(vec![big]);
    assert!(journal.flush(Duration::from_secs(10)));
    assert!(journal.length() > COMPACT_ABOVE);
    assert!(journal.compact_if_needed(|| vec![JournalEntry::head("mock"), JournalEntry::new(OP_TABS)]));
    assert!(journal.flush(Duration::from_secs(10)));
    assert!(journal.length() < 200);
    assert_eq!(ops(&read_back(dir.path())), ["head", "tabs"]);
    assert!(!journal.compact_if_needed(Vec::new));
}

// ── AP-SESS-06: ops and JSON ───────────────────────────────────────────────

#[test]
fn ap_sess_06_every_op_round_trips_through_json_and_through_the_file() {
    let entries = every_op();
    for e in &entries {
        assert_eq!(JournalEntry::from_utf8(&e.to_utf8()).ok().as_ref(), Some(e), "{}", e.op);
    }
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, previous) = open_in(dir.path(), 20);
    assert!(previous.entries.is_empty() && previous.ended_cleanly());
    journal.append(entries.clone());
    assert!(journal.flush(Duration::from_secs(2)));
    drop(journal);
    let read = read_back(dir.path());
    assert_eq!(read.entries, entries);
    assert_eq!(ops(&read), ["head", "gdt", "add", "ren", "del", "mov", "flat", "set", "xset", "tabs", "cls", "bye"]);
}

#[test]
fn ap_sess_06_json_omits_nulls_and_writes_properties_in_the_c_sharp_order() {
    assert_eq!(JournalEntry::bye().to_utf8(), br#"{"op":"bye"}"#);
    assert_eq!(JournalEntry::head("mock").to_utf8(), br#"{"op":"head","v":1,"env":"mock"}"#);
    let tabs = JournalEntry {
        tabs: Some(vec![JournalTab { gdt: "a.gdt".into(), name: "x".into(), preview: true }]),
        active: Some(0),
        ..JournalEntry::new(OP_TABS)
    };
    assert_eq!(tabs.to_utf8(), br#"{"op":"tabs","tabs":[{"gdt":"a.gdt","name":"x","preview":true}],"active":0}"#);
    let set = JournalEntry {
        changes: Some(vec![
            JournalChange { key: "a".into(), old: Some("1".into()), new: Some("2".into()) },
            JournalChange { key: "b".into(), old: None, new: Some("3".into()) },
            JournalChange { key: "c".into(), old: Some("4".into()), new: None },
        ]),
        ..text_entry(OP_SET, "ar")
    };
    assert_eq!(
        set.to_utf8(),
        br#"{"op":"set","gdt":"mp_weapons.gdt","name":"ar","ch":[{"k":"a","o":"1","n":"2"},{"k":"b","n":"3"},{"k":"c","o":"4"}]}"#
    );
    let cls = JournalEntry {
        type_: Some("smg".into()),
        from: Some("ar".into()),
        keep: Some(false),
        ..text_entry(OP_CLS, "root")
    };
    assert_eq!(
        cls.to_utf8(),
        br#"{"op":"cls","gdt":"mp_weapons.gdt","name":"root","type":"smg","from":"ar","keep":false}"#
    );
    let add = JournalEntry {
        type_: Some("weapon".into()),
        parent: Some("base".into()),
        props: Some([("z", "1"), ("a", "2")].into_iter().collect()),
        extension_props: Some([("e", [("k", "v")].into_iter().collect::<OrderedMap<String>>())].into_iter().collect()),
        ..text_entry(OP_ADD, "ar")
    };
    assert_eq!(
        add.to_utf8(),
        br#"{"op":"add","gdt":"mp_weapons.gdt","name":"ar","type":"weapon","parent":"base","props":{"z":"1","a":"2"},"xprops":{"e":{"k":"v"}}}"#
    );
}

#[test]
fn ap_sess_06_json_escapes_like_system_text_json_defaults() {
    let entry = JournalEntry {
        props: Some(
            [("k<1>", "1+1 & 'q' `t`"), ("b", "\u{E9}\u{1F600} \"q\" \\ \n\t\u{1} \u{7F} /")].into_iter().collect(),
        ),
        ..text_entry(OP_FLAT, "ar")
    };
    let want = r#"{"op":"flat","gdt":"mp_weapons.gdt","name":"ar","props":{"k\u003C1\u003E":"1\u002B1 \u0026 \u0027q\u0027 \u0060t\u0060","b":"\u00E9\uD83D\uDE00 \u0022q\u0022 \\ \n\t\u0001 \u007F /"}}"#;
    assert_eq!(String::from_utf8_lossy(&entry.to_utf8()), want);
    assert_eq!(JournalEntry::from_utf8(want.as_bytes()).ok(), Some(entry));
}

#[test]
fn ap_sess_06_reading_is_tolerant_in_the_ways_system_text_json_is() {
    // Unknown properties are skipped, absent ones are empty, raw UTF-8 reads as well as escapes.
    let e = JournalEntry::from_utf8("{\"future\":{\"a\":[1]},\"name\":\"caf\u{E9}\"}".as_bytes());
    assert_eq!(e.as_ref().map(|e| (e.op.as_str(), e.name.as_deref())).ok(), Some(("", Some("caf\u{E9}"))));
    assert!(JournalEntry::from_utf8(b"null").is_err());
    assert!(JournalEntry::from_utf8(b"{\"op\":").is_err());
    assert!(JournalEntry::from_utf8(br#"{"op":5}"#).is_err());
    // A repeated dictionary key keeps its first place and its last value.
    let p = JournalEntry::from_utf8(br#"{"op":"add","props":{"a":"1","b":"2","a":"3"}}"#).ok().and_then(|e| e.props);
    assert_eq!(
        p.map(|p| p.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>()),
        Some(vec!["a=3".into(), "b=2".into()])
    );
}

#[test]
fn ap_sess_06_a_journal_left_by_apex_0_4_4_restores() {
    // Frames exactly as the C# writer lays them out: its escaping, its property order, its CRC.
    let payloads: [&str; 6] = [
        r#"{"op":"head","v":1,"env":"live-7b15bd96c1fd"}"#,
        r#"{"op":"add","gdt":"mp_weapons.gdt","name":"ar_\u003Ctest\u003E","type":"weapon","parent":"base","props":{"a":"1\u002B1","b":"\u00E9\uD83D\uDE00 \u0022q\u0022 \\ \n"}}"#,
        r#"{"op":"set","gdt":"mp_weapons.gdt","name":"ar_\u003Ctest\u003E","ch":[{"k":"damage","o":"10","n":"12"},{"k":"new","n":"1"}]}"#,
        r#"{"op":"xset","gdt":"mp_weapons.gdt","name":"ar","type":"bo3.ext","ch":[{"k":"k","o":"v"}]}"#,
        r#"{"op":"tabs","tabs":[{"gdt":"mp_weapons.gdt","name":"ar","preview":false}],"active":0}"#,
        r#"{"op":"bye"}"#,
    ];
    let bytes: Vec<u8> = payloads.iter().flat_map(|p| frame(p.as_bytes())).collect();
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    fs::write(journal_path(dir.path()), &bytes).ok();
    let (journal, previous) = open_in(dir.path(), 20);
    assert_eq!(ops(&previous), ["head", "add", "set", "xset", "tabs", "bye"]);
    assert!(previous.ended_cleanly() && previous.damaged_regions == 0);
    assert_eq!(previous.valid_length, bytes.len() as u64);
    let add = &previous.entries[1];
    assert_eq!(add.name.as_deref(), Some("ar_<test>"));
    assert_eq!(add.props.as_ref().and_then(|p| p.get("a")).map(String::as_str), Some("1+1"));
    assert_eq!(add.props.as_ref().and_then(|p| p.get("b")).map(String::as_str), Some("\u{E9}\u{1F600} \"q\" \\ \n"));
    assert_eq!(previous.entries[2].changes.as_ref().map(Vec::len), Some(2));
    assert_eq!(previous.entries[4].active, Some(0));
    drop(journal);

    // And the other way: what this port writes is byte for byte what C# would have written.
    for (entry, payload) in previous.entries.iter().zip(payloads) {
        assert_eq!(String::from_utf8_lossy(&entry.to_utf8()), payload);
    }
    let (journal, _) = open_in(dir.path(), 20);
    journal.rewrite(previous.entries.clone());
    assert!(journal.flush(Duration::from_secs(2)));
    drop(journal);
    assert_eq!(fs::read(journal_path(dir.path())).ok(), Some(bytes));
}

// ── AP-SESS-08: the closing record ─────────────────────────────────────────

#[test]
fn ap_sess_08_a_clean_close_appends_bye_and_the_next_launch_sees_it() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 60_000);
    journal.append(vec![JournalEntry::head("mock")]);
    journal.append_deferred(vec![set_entry("ar", "11")]);
    assert!(journal.close());
    drop(journal);
    let (journal, previous) = open_in(dir.path(), 20);
    assert_eq!(ops(&previous), ["head", "set", "bye"], "waiting edits go in before the bye");
    assert!(previous.ended_cleanly());
    drop(journal);
}

#[test]
fn ap_sess_08_no_bye_means_a_crash() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 20);
    journal.append(vec![JournalEntry::head("mock"), set_entry("ar", "11")]);
    assert!(journal.flush_for_crash());
    drop(journal);
    let (journal, previous) = open_in(dir.path(), 20);
    assert_eq!(ops(&previous), ["head", "set"]);
    assert!(!previous.ended_cleanly());
    // The new run starts after the crash's records and ends cleanly on its own.
    assert!(journal.close());
    drop(journal);
    assert!(read_back(dir.path()).ended_cleanly());
}

#[test]
fn ap_sess_08_an_empty_journal_counts_as_clean_and_the_flush_waits_are_3_and_2_seconds() {
    assert!(ReadResult::default().ended_cleanly());
    assert_eq!(CLOSE_FLUSH_TIMEOUT, Duration::from_secs(3));
    assert_eq!(CRASH_FLUSH_TIMEOUT, Duration::from_secs(2));
}

#[test]
fn ap_sess_08_flush_with_nothing_queued_is_true_and_append_reports_queued() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
    let (journal, _) = open_in(dir.path(), 20);
    assert!(journal.flush(Duration::from_secs(2)));
    assert!(journal.append(vec![JournalEntry::bye()]));
}

#[test]
fn ap_sess_env_from_system_reads_without_panicking() {
    // The one place the process environment is read; its values are the machine's, so only the shape is checked.
    let env = SessionEnv::from_system();
    assert_eq!(env.force_mock, std::env::var("APEX_FORCE_MOCK").is_ok_and(|v| v == "1"));
}
