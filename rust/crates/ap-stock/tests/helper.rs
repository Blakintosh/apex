//! AP-LIB-03: `stocklib serve` as a child process, against a fake helper that speaks the JSON-lines protocol from a
//! script: ready, progress, results, errors, slow answers (timeouts, cancel), a helper that dies, one that talks too
//! much, one that ignores shutdown.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use ap_stock::{CancelToken, HelperSettings, STDERR_KEEP, StockError, StockHelper};
use serde_json::{Map, Value, json};
use support::{FakeHelper, PATIENCE, eventually};

fn settings() -> HelperSettings {
    HelperSettings { ready_timeout: Duration::from_secs(10), shutdown_grace: Duration::from_millis(300), max_line: 1024 * 1024 }
}

fn start(fake: &FakeHelper) -> Arc<StockHelper> {
    Arc::new(StockHelper::start(&fake.exe, Some("C:\\bo3"), Some(Path::new("C:\\db\\stock.db")), settings()).unwrap())
}

fn ready(helper: &StockHelper) {
    helper.wait_ready(PATIENCE, &CancelToken::new()).unwrap();
}

fn params(value: Value) -> Option<Map<String, Value>> {
    value.as_object().cloned()
}

#[test]
fn ap_lib_03_the_helper_is_started_with_serve_install_and_db_in_its_own_folder() {
    let fake = FakeHelper::new(&json!({}));
    let helper = start(&fake);
    ready(&helper);
    let args = std::fs::read_to_string(fake.dir.path().join("args.txt")).unwrap();
    assert_eq!(args, "serve\n--install\nC:\\bo3\n--db\nC:\\db\\stock.db", "and it ran in the exe's folder, where it read fake.json");
}

#[test]
fn ap_lib_03_no_install_and_no_db_leave_the_flags_out() {
    let fake = FakeHelper::new(&json!({}));
    let helper = StockHelper::start(&fake.exe, None, None, settings()).unwrap();
    ready(&helper);
    assert_eq!(std::fs::read_to_string(fake.dir.path().join("args.txt")).unwrap(), "serve");
}

#[test]
fn ap_lib_03_a_helper_that_can_not_start_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let error = StockHelper::start(&dir.path().join("missing.exe"), None, None, settings()).unwrap_err();
    assert!(!error.is_empty());
}

#[test]
fn ap_lib_03_ready_carries_the_helpers_version() {
    let fake = FakeHelper::new(&json!({ "version": "9.8.7" }));
    let helper = start(&fake);
    assert_eq!(helper.wait_ready(PATIENCE, &CancelToken::new()).unwrap(), "9.8.7");
}

#[test]
fn ap_lib_03_a_request_gets_its_result_and_ids_count_up_from_one() {
    let fake = FakeHelper::new(&json!({ "methods": { "deps": { "result": { "root": 4 } } } }));
    let helper = start(&fake);
    ready(&helper);
    let cancel = CancelToken::new();
    assert_eq!(helper.call("deps", params(json!({ "type": "xmodel" })), None, &cancel).unwrap(), json!({ "root": 4 }));
    helper.call("deps", None, None, &cancel).unwrap();
    let sent = fake.requests();
    assert_eq!(sent[0], json!({ "id": 1, "method": "deps", "params": { "type": "xmodel" } }));
    assert_eq!(sent[1], json!({ "id": 2, "method": "deps" }), "no params object when there are none");
}

#[test]
fn ap_lib_03_empty_params_are_left_out() {
    let fake = FakeHelper::new(&json!({ "methods": { "status": { "result": {} } } }));
    let helper = start(&fake);
    ready(&helper);
    helper.call("status", params(json!({})), None, &CancelToken::new()).unwrap();
    assert_eq!(fake.requests()[0], json!({ "id": 1, "method": "status" }));
}

#[test]
fn ap_lib_03_an_error_answer_fails_the_request_with_the_helpers_message() {
    let fake = FakeHelper::new(&json!({ "methods": { "describe": { "error": { "message": "no such asset" } } } }));
    let helper = start(&fake);
    ready(&helper);
    let error = helper.call("describe", None, None, &CancelToken::new()).unwrap_err();
    assert_eq!(error, StockError::helper("no such asset"));
    assert_eq!(error.manifest(), None);
}

#[test]
fn ap_lib_03_a_failed_extract_names_its_manifest_so_undo_can_take_it_back() {
    let fake = FakeHelper::new(&json!({ "methods": {
        "extract": { "error": { "message": "disk full", "data": { "manifest": "C:\\x\\extracts\\1.json" } } },
        "undo": { "error": { "message": "x", "data": { "manifest": "" } } },
        "plain": { "error": "just text" },
    } }));
    let helper = start(&fake);
    ready(&helper);
    let cancel = CancelToken::new();
    let error = helper.call("extract", None, None, &cancel).unwrap_err();
    assert_eq!(error.to_string(), "disk full");
    assert_eq!(error.manifest(), Some("C:\\x\\extracts\\1.json"));
    assert_eq!(helper.call("undo", None, None, &cancel).unwrap_err().manifest(), None, "an empty manifest is none");
    assert_eq!(helper.call("plain", None, None, &cancel).unwrap_err().to_string(), "just text");
}

#[test]
fn ap_lib_03_an_unknown_method_is_recognisable_for_old_helpers() {
    let fake = FakeHelper::new(&json!({}));
    let helper = start(&fake);
    ready(&helper);
    let error = helper.call("sounds", None, None, &CancelToken::new()).unwrap_err();
    assert!(error.is_unknown_method(), "{error}");
}

#[test]
fn ap_lib_03_progress_events_with_the_requests_id_reach_the_handler_before_the_answer() {
    let fake = FakeHelper::new(&json!({ "methods": { "extract": {
        "events": [ { "event": "asset", "name": "a", "done": 1, "total": 2 }, { "event": "done" } ],
        "result": { "name": "x" },
    } } }));
    let helper = start(&fake);
    ready(&helper);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let handler: ap_stock::EventHandler = Arc::new(move |e: &Value| sink.lock().unwrap().push(e.clone()));
    helper.call("extract", None, Some(handler), &CancelToken::new()).unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0]["name"], "a");
    assert_eq!(seen[0]["id"], 1);
}

#[test]
fn ap_lib_03_answers_may_arrive_in_any_order() {
    let fake = FakeHelper::new(&json!({ "methods": {
        "slow": { "delay_ms": 1500, "result": { "which": "slow" } },
        "fast": { "result": { "which": "fast" } },
    } }));
    let helper = start(&fake);
    ready(&helper);
    let slow = {
        let helper = Arc::clone(&helper);
        thread::spawn(move || helper.call("slow", None, None, &CancelToken::new()))
    };
    fake.wait_for_request("slow");
    let started = Instant::now();
    assert_eq!(helper.call("fast", None, None, &CancelToken::new()).unwrap()["which"], "fast");
    assert!(started.elapsed() < Duration::from_millis(1200), "the fast answer did not wait for the slow one");
    assert_eq!(slow.join().unwrap().unwrap()["which"], "slow");
}

#[test]
fn ap_lib_03_stray_lines_on_stdout_are_ignored() {
    let fake = FakeHelper::new(&json!({
        "stray": ["not json at all", "42", "{\"id\":999,\"result\":1}", "{\"event\":\"other\"}"],
        "methods": { "status": { "result": { "ok": true } } },
    }));
    let helper = start(&fake);
    ready(&helper);
    assert_eq!(helper.call("status", None, None, &CancelToken::new()).unwrap(), json!({ "ok": true }));
}

// ── Cancel ──────────────────────────────────────────────────────────────

#[test]
fn ap_lib_03_cancelling_a_read_stops_the_wait_and_tells_the_helper() {
    let fake = FakeHelper::new(&json!({ "methods": { "deps": { "delay_ms": 3000, "result": {} } } }));
    let helper = start(&fake);
    ready(&helper);
    let cancel = CancelToken::new();
    let call = {
        let (helper, cancel) = (Arc::clone(&helper), cancel.clone());
        thread::spawn(move || helper.call("deps", None, None, &cancel))
    };
    fake.wait_for_request("deps");
    let started = Instant::now();
    cancel.cancel();
    assert_eq!(call.join().unwrap(), Err(StockError::Cancelled));
    assert!(started.elapsed() < Duration::from_millis(2500), "the wait ended at once, not when the helper answered");
    let sent = fake.wait_for_request("cancel");
    assert_eq!(sent["params"]["id"], 1);
}

#[test]
fn ap_lib_03_a_token_cancelled_before_the_call_cancels_it_at_once() {
    let fake = FakeHelper::new(&json!({ "methods": { "deps": { "delay_ms": 1000, "result": {} } } }));
    let helper = start(&fake);
    ready(&helper);
    let cancel = CancelToken::new();
    cancel.cancel();
    assert_eq!(helper.call("deps", None, None, &cancel), Err(StockError::Cancelled));
}

#[test]
fn ap_lib_03_cancelling_a_write_stops_the_wait_but_is_not_sent_and_the_helper_stays_writing() {
    let fake = FakeHelper::new(&json!({ "methods": { "extract": { "delay_ms": 1200, "result": { "name": "x" } } } }));
    let helper = start(&fake);
    ready(&helper);
    let cancel = CancelToken::new();
    let call = {
        let (helper, cancel) = (Arc::clone(&helper), cancel.clone());
        thread::spawn(move || helper.call("extract", None, None, &cancel))
    };
    fake.wait_for_request("extract");
    assert!(helper.is_writing());
    cancel.cancel();
    assert_eq!(call.join().unwrap(), Err(StockError::Cancelled));
    assert!(helper.is_writing(), "the clone is still running: closing Apex must wait or ask");
    eventually("the extract to answer and the helper to stop writing", || !helper.is_writing());
    assert!(fake.requests_of("cancel").is_empty(), "a write is never cancelled in the helper");
}

#[test]
fn ap_lib_03_each_writing_method_counts_as_writing() {
    let fake = FakeHelper::new(&json!({ "methods": {
        "undo": { "delay_ms": 600, "result": {} },
        "sound_export": { "delay_ms": 600, "result": {} },
        "deps": { "delay_ms": 600, "result": {} },
    } }));
    let helper = start(&fake);
    ready(&helper);
    for (method, writes) in [("undo", true), ("sound_export", true), ("deps", false)] {
        let call = {
            let helper = Arc::clone(&helper);
            let method = method.to_owned();
            thread::spawn(move || helper.call(&method, None, None, &CancelToken::new()))
        };
        eventually("the request to be in flight", || fake.requests_of(method).len() == 1);
        assert_eq!(helper.is_writing(), writes, "{method}");
        call.join().unwrap().unwrap();
    }
}

// ── The helper going away, saying too much, closing ─────────────────────

#[test]
fn ap_lib_03_a_helper_that_dies_mid_request_fails_it_with_its_last_words() {
    let fake = FakeHelper::new(&json!({ "methods": { "deps": { "die": "boom: out of memory" } } }));
    let helper = start(&fake);
    ready(&helper);
    let error = helper.call("deps", None, None, &CancelToken::new()).unwrap_err();
    assert_eq!(error.to_string(), "The stock helper stopped: boom: out of memory");
    assert!(!helper.is_running());
}

#[test]
fn ap_lib_03_a_helper_that_stops_with_nothing_to_say_says_so() {
    let fake = FakeHelper::new(&json!({ "methods": { "deps": { "die": "" } } }));
    let helper = start(&fake);
    ready(&helper);
    let error = helper.call("deps", None, None, &CancelToken::new()).unwrap_err();
    assert_eq!(error.to_string(), "The stock helper stopped.", "an empty last word is not shown after a colon");
}

#[test]
fn ap_lib_03_a_helper_that_exits_before_ready_fails_the_wait_with_its_stderr() {
    let fake = FakeHelper::new(&json!({ "exit_at_start": true, "stderr": "stock.db is locked\n" }));
    let helper = start(&fake);
    let error = helper.wait_ready(PATIENCE, &CancelToken::new()).unwrap_err();
    assert_eq!(error.to_string(), "The stock helper stopped: stock.db is locked");
    eventually("the helper to be seen gone", || !helper.is_running());
}

#[test]
fn ap_lib_03_a_helper_that_never_says_ready_times_out() {
    let fake = FakeHelper::new(&json!({ "ready": false }));
    let helper = start(&fake);
    let started = Instant::now();
    assert_eq!(helper.wait_ready(Duration::from_millis(300), &CancelToken::new()), Err(StockError::Timeout));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(StockError::Timeout.to_string(), "The operation has timed out.");
}

#[test]
fn ap_lib_03_waiting_for_ready_can_be_cancelled() {
    let fake = FakeHelper::new(&json!({ "ready": false }));
    let helper = start(&fake);
    let cancel = CancelToken::new();
    let waiter = {
        let (helper, cancel) = (Arc::clone(&helper), cancel.clone());
        thread::spawn(move || helper.wait_ready(PATIENCE, &cancel))
    };
    for _ in 0..5 {
        support::wait_a_little();
    }
    cancel.cancel();
    assert_eq!(waiter.join().unwrap(), Err(StockError::Cancelled));
}

#[test]
fn ap_lib_03_the_last_8192_characters_of_stderr_are_kept() {
    let lines: String = (0..2000).map(|i| format!("diagnostic line {i:04}\n")).collect();
    let fake = FakeHelper::new(&json!({ "stderr": lines, "methods": { "x": { "result": {} } } }));
    let helper = start(&fake);
    ready(&helper);
    // the error pipe is read by its own thread; wait for the last line to land
    eventually("stderr to be read", || helper.diagnostics().contains("diagnostic line 1999"));
    let kept = helper.diagnostics();
    assert_eq!(kept.chars().count(), STDERR_KEEP);
    assert!(kept.ends_with("diagnostic line 1999\n"));
    assert!(!kept.contains("diagnostic line 0000"));
}

#[test]
fn ap_lib_fix_a_helper_line_has_a_ceiling() {
    // 0.4.4's ReadLine grew without bound for a line with no end. Here an answer over the ceiling fails its own
    // request in words, is dropped, and the helper's next answer reads normally.
    let fake = FakeHelper::new(&json!({ "methods": {
        "huge": { "result": { "k": 1 }, "pad": 5_000_000 },
        "small": { "result": { "k": 2 } },
    } }));
    let helper = start(&fake);
    ready(&helper);
    let cancel = CancelToken::new();
    let error = helper.call("huge", None, None, &cancel).unwrap_err();
    assert_eq!(error.to_string(), "The stock helper sent an answer of 4.8 MiB, more than Apex reads.");
    assert_eq!(helper.call("small", None, None, &cancel).unwrap()["k"], 2);
    assert!(helper.is_running());
}

#[test]
fn ap_lib_03_close_asks_the_helper_to_shut_down_and_it_exits() {
    let fake = FakeHelper::new(&json!({}));
    let helper = start(&fake);
    ready(&helper);
    helper.close();
    assert!(helper.wait_exit(PATIENCE));
    assert_eq!(fake.wait_for_request("shutdown"), json!({ "id": 0, "method": "shutdown" }));
    assert_eq!(
        helper.call("status", None, None, &CancelToken::new()).unwrap_err().to_string(),
        "The stock helper is closed."
    );
    helper.close();
}

#[test]
fn ap_lib_03_an_idle_helper_that_ignores_shutdown_is_killed_after_the_grace() {
    let fake = FakeHelper::new(&json!({ "ignore_shutdown": true }));
    let helper = start(&fake);
    ready(&helper);
    let started = Instant::now();
    helper.close();
    assert!(helper.wait_exit(PATIENCE), "killed with its tree after the grace");
    assert!(started.elapsed() >= Duration::from_millis(250), "it was given its grace first");
}

#[test]
fn ap_lib_03_a_helper_that_is_writing_is_never_killed_on_close() {
    let fake = FakeHelper::new(&json!({ "ignore_shutdown": false, "methods": { "extract": { "delay_ms": 1500, "result": { "name": "x" } } } }));
    let helper = start(&fake);
    ready(&helper);
    let call = {
        let helper = Arc::clone(&helper);
        thread::spawn(move || helper.call("extract", None, None, &CancelToken::new()))
    };
    fake.wait_for_request("extract");
    helper.close();
    // well past the 300 ms grace an idle helper would have been killed after
    assert!(!helper.wait_exit(Duration::from_millis(900)), "still writing, so still alive");
    assert_eq!(call.join().unwrap().unwrap()["name"], "x", "the clone finished and answered");
    assert!(helper.wait_exit(PATIENCE), "then it saw its input closed and exited");
}

#[test]
fn ap_lib_03_dropping_the_helper_closes_it() {
    let fake = FakeHelper::new(&json!({}));
    let helper = start(&fake);
    ready(&helper);
    drop(helper);
    fake.wait_for_request("shutdown");
}
