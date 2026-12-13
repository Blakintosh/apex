use std::path::{Path, PathBuf};
use std::time::Duration;

use ap_files::session::{COMPACT_ABOVE, JournalEntry, JournalTab, OP_BYE, OP_SET, OP_TABS, SessionJournal, WRITE_DELAY};
use ap_model::plan::EditTag;
use ap_model::record::Timestamp;

use super::*;
use crate::persist::journal_map::{Journaled, tabs_entry};
use crate::persist::save_text::{NOTHING_TO_SAVE, SAMPLE_DATA};
use crate::persist::test_store::store;

const BO3: &str = r"C:\bo3";

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("apex-flow-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn item(asset: &str, kind: AssetConflictKind, tag: EditTag, keep_mine: bool) -> ConflictItem {
    ConflictItem {
        file: "a.gdt".into(),
        asset: asset.into(),
        what: String::new(),
        lines: Vec::new(),
        can_choose: true,
        keep_mine,
        kind,
        tag: Some(tag),
    }
}

// ── Ctrl+S ──────────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_save_01_ctrl_s_does_nothing_while_a_save_runs_or_typing_is_being_committed() {
    assert!(save_may_begin(false, false));
    assert!(!save_may_begin(true, false), "a save is running");
    assert!(!save_may_begin(false, true), "typing is still being committed");
}

#[test]
fn ap_save_01_nothing_to_save_a_problem_or_a_write() {
    let mut s = store();
    let plan = s.plan_save(Some(Path::new(BO3)), &[]);
    assert_eq!(plan_verdict(&plan), PlanVerdict::Nothing);
    assert_eq!(crate::persist::save_text::with_resolution(None, None), NOTHING_TO_SAVE);

    let gun = s.find("gun").unwrap();
    s.set_value(gun, "damage", Some("45"), false, Timestamp(1));
    let plan = s.plan_save(Some(Path::new(BO3)), &[]);
    assert_eq!(plan_verdict(&plan), PlanVerdict::Write);

    let mut bad = plan;
    bad.problems = vec!["first problem".into(), "second problem".into()];
    assert_eq!(
        plan_verdict(&bad),
        PlanVerdict::Problem { text: "first problem".into(), detail: "first problem\nsecond problem".into() },
        "the first problem is the banner, every one is its detail, and nothing is written"
    );
}

#[test]
fn ap_save_15_a_failed_save_keeps_every_edit_and_retry_plans_the_same_files() {
    use ap_model::plan::{FileOutcome, FileStatus};
    let mut s = store();
    let (gun, nade) = (s.find("gun").unwrap(), s.find("nade").unwrap());
    s.set_value(gun, "damage", Some("45"), false, Timestamp(1));
    s.set_value(nade, "fuse", Some("4"), false, Timestamp(2));
    let plan = s.plan_save(Some(Path::new(BO3)), &[]);
    let paths = |p: &ap_model::plan::SavePlan| p.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>();
    assert_eq!(plan.files.len(), 2, "both GDTs have changes");
    // Neither file was written (locked, read-only, the disk full): nothing is committed.
    let outcomes: Vec<FileOutcome<'_>> = plan
        .files
        .iter()
        .map(|_| FileOutcome { status: FileStatus::NotSaved, stamp: None, splice: None, removed: false })
        .collect();
    let commit = s.commit_save(&plan, &outcomes);
    assert!(commit.saved.is_empty());
    assert!(s.record(gun).has_session_edits() && s.record(nade).has_session_edits(), "the edits are still here");
    assert_eq!(s.value(gun, "damage"), Some("45"));
    // Retry plans the same GDTs again, through the same checks (the stamps a save expects are unchanged).
    let again = s.plan_save(Some(Path::new(BO3)), &[]);
    assert_eq!(paths(&again), paths(&plan));
    assert_eq!(plan_verdict(&again), PlanVerdict::Write);
}

#[test]
fn ap_save_15_retry_waits_for_a_running_save_and_a_clean_save_retires_it() {
    // Retry goes through the same gate as Ctrl+S (`Persist::is_save_running`): never a second write at once.
    assert!(!save_may_begin(true, false), "a save is running: Retry would write twice");
    assert!(RETRY_WAITS.contains("still here"));
    assert!(clears_retry(false, false), "everything planned was written");
    assert!(!clears_retry(true, false), "a file still failed: its Retry stays");
    assert!(!clears_retry(false, true), "a conflict is still open");
}

#[test]
fn ap_save_03_sample_data_refuses_to_save_with_its_line() {
    assert_eq!(save_start(false, true), SaveStart::Sample(SAMPLE_DATA));
    assert_eq!(
        SAMPLE_DATA,
        "This is sample data (no BO3 install was found), so there are no GDT files to save to."
    );
    assert_eq!(save_start(false, false), SaveStart::Sample(SAMPLE_DATA), "sample data is said before backups");
    assert_eq!(save_start(true, false), SaveStart::NoBackups);
    assert_eq!(save_start(true, true), SaveStart::Go);
}

// ── Restore previous ────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_save_19_restore_is_refused_for_a_gdt_with_unsaved_changes_only() {
    let mut s = store();
    let (a, b) = (s.find_gdt("source_data/a.gdt").unwrap(), s.find_gdt("source_data/b.gdt").unwrap());
    assert!(!gdt_has_unsaved(&s, a) && !gdt_has_unsaved(&s, b));
    let gun = s.find("gun").unwrap();
    s.set_value(gun, "damage", Some("45"), false, Timestamp(1));
    assert!(gdt_has_unsaved(&s, a));
    assert!(!gdt_has_unsaved(&s, b), "another GDT's restore isn't blocked");
    s.discard_all();
    assert!(!gdt_has_unsaved(&s, a));
    let nade = s.find("nade").unwrap();
    s.rename(nade, "nade2", &[]).unwrap();
    assert!(gdt_has_unsaved(&s, b), "a rename is unsaved too");
}

#[test]
fn ap_save_19_restore_texts() {
    assert_eq!(
        restore_unsaved_text("a.gdt"),
        "a.gdt has unsaved changes. Save or discard them before restoring its previous version."
    );
    assert_eq!(
        restore_no_backup_text("a.gdt"),
        "There is no earlier version of a.gdt to go back to: Apex keeps one each time it saves the file."
    );
    assert_eq!(restore_failed_text("a.gdt"), "Apex couldn't restore a.gdt.");
    assert_eq!(
        restored_status("a.gdt", "14:05"),
        "Restored a.gdt to how it was before the save at 14:05. The version it replaced is backed up too."
    );
}

// ── The conflict dialog's choices ───────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_save_21_keep_mine_keeps_the_edit_and_a_lost_asset_is_written_back_new() {
    let mut s = store();
    let gun = s.find("gun").unwrap();
    s.set_value(gun, "damage", Some("45"), false, Timestamp(1));
    let items = [item("gun", AssetConflictKind::MissingOnDisk, EditTag::Record(gun), true)];
    let c = apply_choices(&mut s, &items);
    assert_eq!(c.keep, vec![EditTag::Record(gun)]);
    assert!(c.took.is_empty() && c.undeleted.is_empty() && c.take_file.is_empty());
    assert!(s.record(gun).disk().is_none(), "forgotten from the disk, so it is written as a new asset");
}

#[test]
fn ap_save_21_take_the_files_drops_that_assets_changes_and_on_a_delete_undoes_it() {
    let mut s = store();
    let gun = s.find("gun").unwrap();
    s.set_value(gun, "damage", Some("45"), false, Timestamp(1));
    let nade = s.find("nade").unwrap();
    s.delete(nade, Timestamp(2)).unwrap();
    assert!(s.find("nade").is_none());
    let items = [
        item("gun", AssetConflictKind::ValuesChanged, EditTag::Record(gun), false),
        item("nade", AssetConflictKind::ChangedBeforeDelete, EditTag::Record(nade), false),
    ];
    let c = apply_choices(&mut s, &items);
    assert!(c.keep.is_empty());
    assert_eq!(c.took, vec!["gun".to_owned()]);
    assert_eq!(c.undeleted, vec!["nade".to_owned()]);
    assert_eq!(c.take_file, vec![gun], "its values are replaced once the file is re-read");
    assert!(s.find("nade").is_some(), "the delete is undone");
    assert_eq!(
        crate::persist::save_text::resolution(&c.took, &c.undeleted).unwrap(),
        "Took the file's version of gun; Kept nade as the file has it (not deleted)"
    );
}

#[test]
fn ap_save_21_save_is_blocked_while_an_item_cannot_be_chosen() {
    use ap_gdt::edits::AssetConflict;
    let c = AssetConflict { edit: 0, asset: "gun".into(), kind: AssetConflictKind::NameTaken, keys: Vec::new() };
    let it = crate::persist::save_text::conflict_item("a.gdt", &c, "gun2", None, true);
    assert!(!it.can_choose);
    assert!(it.what.starts_with("The file already has an asset named gun2."));
    assert!(it.keep_mine, "Keep mine is the default");
}

// ── The journal ─────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_sess_05_the_wait_is_250_ms_and_the_limit_8_mib() {
    assert_eq!(WRITE_DELAY, Duration::from_millis(250));
    assert_eq!(COMPACT_ABOVE, 8 * 1024 * 1024);
}

#[test]
fn ap_sess_05_later_edits_join_the_wait_they_do_not_restart_it() {
    let mut t = FlushTimer::default();
    assert!(t.request(), "the first edit starts the wait");
    assert!(!t.request(), "the second joins it");
    assert!(!t.request());
    t.fired();
    assert!(t.request(), "after the flush, the next edit starts a new wait");
}

fn open(dir: &Path) -> SessionJournal {
    SessionJournal::open(dir).expect("opens").0
}

fn read(dir: &Path) -> ap_files::session::ReadResult {
    SessionJournal::read(&dir.join(ap_files::session::FILE_NAME)).unwrap()
}

#[test]
fn ap_save_28_a_flush_journals_what_changed_and_nothing_when_nothing_did() {
    let dir = scratch("flush");
    let journal = open(&dir);
    let mut s = store();
    let mut journaled = Journaled::default();
    let head = JournalEntry::head("k");
    journaled.reset(&s, tabs_entry(&s, &[], None));
    journal.append(vec![head.clone()]);

    let step = |s: &ap_model::store::AssetStore, j: &mut Journaled, limit| {
        flush_step(&journal, j, s, head.clone(), &[], tabs_entry(s, &[], None), limit)
    };
    assert_eq!(step(&s, &mut journaled, COMPACT_ABOVE), Flush::Nothing);

    let gun = s.find("gun").unwrap();
    s.set_value(gun, "damage", Some("45"), false, Timestamp(1));
    assert_eq!(step(&s, &mut journaled, COMPACT_ABOVE), Flush::Appended);
    assert_eq!(step(&s, &mut journaled, COMPACT_ABOVE), Flush::Nothing, "already journaled");
    assert!(journal.flush(Duration::from_secs(3)));
    let entries = read(&dir).entries;
    assert!(entries.iter().any(|e| e.op == OP_SET && e.name.as_deref() == Some("gun")));
    drop(journal);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ap_save_28_past_the_limit_the_journal_is_rewritten_compactly() {
    let dir = scratch("compact");
    let journal = open(&dir);
    let mut s = store();
    let gun = s.find("gun").unwrap();
    let mut journaled = Journaled::default();
    let head = JournalEntry::head("k");
    journaled.reset(&s, tabs_entry(&s, &[], None));
    // Many edits to one value: the journal grows with each, a rewrite holds only the last.
    for i in 0..20 {
        s.set_value(gun, "damage", Some(&format!("{}", 100 + i)), false, Timestamp(i));
        flush_step(&journal, &mut journaled, &s, head.clone(), &[], tabs_entry(&s, &[], None), COMPACT_ABOVE);
    }
    assert!(journal.flush(Duration::from_secs(3)));
    let before = journal.length();
    s.set_value(gun, "damage", Some("999"), false, Timestamp(99));
    let did = flush_step(&journal, &mut journaled, &s, head.clone(), &[], tabs_entry(&s, &[], None), 0);
    assert_eq!(did, Flush::Rewritten);
    assert!(journal.flush(Duration::from_secs(3)));
    assert!(journal.length() < before, "{} !< {before}", journal.length());
    let sets = read(&dir).entries.into_iter().filter(|e| e.op == OP_SET).count();
    assert_eq!(sets, 1, "one set per asset after a rewrite");
    drop(journal);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ap_sess_08_closing_flushes_what_waits_then_says_bye() {
    let dir = scratch("bye");
    let journal = open(&dir);
    let mut s = store();
    let mut journaled = Journaled::default();
    let head = JournalEntry::head("k");
    journaled.reset(&s, tabs_entry(&s, &[], None));
    journal.append(vec![head.clone()]);
    let gun = s.find("gun").unwrap();
    s.set_value(gun, "damage", Some("45"), false, Timestamp(1));
    // Within the 250 ms: the edit hasn't been flushed when the app quits.
    assert!(finish(&journal, &mut journaled, &s, head, &[], tabs_entry(&s, &[], None)));
    drop(journal);
    let r = read(&dir);
    assert!(r.ended_cleanly(), "a clean close ends with bye");
    assert_eq!(r.entries.last().map(|e| e.op.as_str()), Some(OP_BYE));
    assert!(r.entries.iter().any(|e| e.op == OP_SET), "the waiting edit was written first");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ap_sess_08_without_bye_the_next_launch_says_it_closed_unexpectedly() {
    let dir = scratch("crash");
    let journal = open(&dir);
    journal.append(vec![JournalEntry::head("k")]);
    assert!(journal.flush_for_crash());
    drop(journal);
    assert!(!read(&dir).ended_cleanly());
    let _ = std::fs::remove_dir_all(&dir);
}

// ── Tabs ────────────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_sess_12_stock_tabs_are_never_journaled_and_the_active_index_skips_them() {
    let mut s = store();
    let stock = s.stock_record("WEAPON", "ar_stock", "bulletweapon");
    let (gun, nade) = (s.find("gun").unwrap(), s.find("nade").unwrap());
    let is_stock = |id| s.is_stock(id);
    let b = BenchState::of_tabs([(stock, false), (gun, true), (nade, false)], Some(nade), true, is_stock);
    assert_eq!(b.tabs, vec![(gun, true), (nade, false)]);
    assert_eq!(b.active, Some(1), "the index counts the journaled tabs only");
    let b = BenchState::of_tabs([(gun, false), (stock, false)], Some(stock), false, is_stock);
    assert_eq!((b.tabs.len(), b.active), (1, None), "a stock tab active is no active tab");
    let entry = tabs_entry(&s, &b.tabs, b.active);
    assert_eq!(entry.op, OP_TABS);
    assert_eq!(entry.active, Some(-1));
}

#[test]
fn ap_sess_12_tabs_come_back_with_their_preview_flag_and_the_active_one() {
    let s = store();
    let (gun, nade) = (s.find("gun").unwrap(), s.find("nade").unwrap());
    let entry = tabs_entry(&s, &[(gun, true), (nade, false)], Some(1));
    let (open, active) = resolve_tabs(&s, &entry);
    assert_eq!(open, vec![(gun, true), (nade, false)]);
    assert_eq!(active, Some(nade));
}

#[test]
fn ap_sess_12_a_gone_asset_is_skipped_and_a_duplicate_opens_once() {
    let s = store();
    let gun = s.find("gun").unwrap();
    let tab = |gdt: &str, name: &str, preview| JournalTab { gdt: gdt.into(), name: name.into(), preview };
    let entry = JournalEntry {
        tabs: Some(vec![
            tab("source_data/a.gdt", "gone", false),
            tab("source_data/a.gdt", "gun", true),
            tab("source_data/a.gdt", "gun", false),
        ]),
        active: Some(0),
        ..JournalEntry::new(OP_TABS)
    };
    let (open, active) = resolve_tabs(&s, &entry);
    assert_eq!(open, vec![(gun, true)]);
    assert_eq!(active, None, "the active tab was the one that is gone");
}

// ── Closing ─────────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_sess_13_a_kept_session_or_no_edits_closes_without_a_prompt() {
    assert_eq!(close_verdict(false, false, 5, true), CloseVerdict::Close);
    assert_eq!(close_verdict(false, false, 0, false), CloseVerdict::Close);
}

#[test]
fn ap_sess_13_an_unkeepable_session_asks_and_names_the_count_and_the_save_key() {
    assert_eq!(
        close_verdict(false, false, 1, false),
        CloseVerdict::LoseEdits(
            "Apex couldn't keep this session on disk, so closing loses the 1 unsaved change. Save them to the GDTs first with Ctrl+S."
                .into()
        )
    );
    let text = match close_verdict(false, false, 1234, false) {
        CloseVerdict::LoseEdits(t) => t,
        other => format!("{other:?}"),
    };
    assert!(text.contains("1,234 unsaved changes") && text.contains("Ctrl+S"), "{text}");
    assert_eq!((LOSE_TITLE, LOSE_VERB), ("Close and lose this session's edits?", "Close and lose them"));
    assert_eq!(close_verdict(true, false, 3, false), CloseVerdict::Close, "after the user chose to lose them");
}

#[test]
fn ap_sess_13_a_stock_copy_still_writing_asks_first_and_close_anyway_goes() {
    assert_eq!(close_verdict(false, true, 0, true), CloseVerdict::StockWriting);
    assert_eq!((STOCK_TITLE, STOCK_VERB), ("Stock files are still being written", "Close anyway"));
    assert_eq!(close_verdict(true, true, 0, true), CloseVerdict::Close);
}

#[test]
fn ap_sess_10_the_chip_tip_follows_whether_the_session_is_kept() {
    assert!(chip_tip(true).contains("Apex keeps them across restarts until then."));
    assert!(chip_tip(false).contains("They are held in memory only."));
}
