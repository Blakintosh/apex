//! AP-SHOTS-12: the journal gate of Apex.Shots (`JournalChecks.KeystrokeCost`): the UI thread's share of journalling is
//! queueing a record, and that stays under a millisecond at p95. The bound is asserted in release builds only
//! (`cargo test --release -p ap-files --test shots_budgets`); a debug build runs the same work and checks the journal
//! wrote what was queued. Temp folders only.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]
#![allow(clippy::disallowed_methods, reason = "a benchmark reads the clock")]
#![allow(clippy::print_stderr, reason = "a benchmark reports its timings")]

use std::time::{Duration, Instant};

use ap_files::session::{JournalChange, JournalEntry, OP_SET, SessionJournal};

#[test]
fn ap_shots_12_queueing_a_journal_record_stays_under_a_millisecond_at_p95() {
    let dir = tempfile::tempdir().unwrap();
    let (journal, _) = SessionJournal::open(dir.path()).unwrap();
    let mut times = Vec::new();
    for i in 0..420 {
        let mut entry = JournalEntry::new(OP_SET);
        entry.gdt = Some("weapons.gdt".to_owned());
        entry.name = Some("wpn_snp_ballista".to_owned());
        entry.changes = Some(vec![JournalChange {
            key: "damage".into(),
            old: Some("30".into()),
            new: Some(format!("{}", 31 + i)),
        }]);
        let started = Instant::now();
        assert!(journal.append_deferred(vec![entry]));
        if i >= 20 {
            times.push(started.elapsed().as_secs_f64() * 1000.0);
        }
    }
    times.sort_by(f64::total_cmp);
    let (median, p95) = (times[times.len() / 2], times[times.len() * 95 / 100]);
    eprintln!(
        "perf  journal queue (UI thread, one set record): median {median:.4} ms, p95 {p95:.4} ms (C# budget: p95 < 1 ms)"
    );
    assert!(journal.flush(Duration::from_secs(5)));
    assert!(journal.length() > 0, "the queued records reached the file");
    if !cfg!(debug_assertions) {
        assert!(p95 < 1.0, "p95 {p95:.4} ms");
    }
}
