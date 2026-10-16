//! Rows AP-BOOT-01..04 and AP-LIB-15: forwarding `asset://` links to the running Apex. Every pipe and mutex here has a
//! name no other test or process uses; nothing touches a real Apex's `Apex.Links.<user>.<session>`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::{self, Receiver};

use super::*;

/// A pipe name for this test alone.
fn unique(tag: &str) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!("Apex.Links.test-{tag}.{}.{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst))
}

fn listening(name: &str) -> (LinkListener, Receiver<String>) {
    let (tx, rx) = mpsc::channel();
    let listener = listen(name, move |link| {
        let _ = tx.send(link);
    })
    .unwrap();
    (listener, rx)
}

fn got(rx: &Receiver<String>) -> String {
    rx.recv_timeout(Duration::from_secs(5)).expect("a link within five seconds")
}

fn nothing_more(rx: &Receiver<String>) {
    assert_eq!(rx.recv_timeout(Duration::from_millis(300)), Err(mpsc::RecvTimeoutError::Timeout));
}

/// Opens the pipe as a raw sender, waiting for it as `try_forward` does.
fn connect(name: &str) -> std::fs::File {
    let path = pipe_path(name);
    for _ in 0..500 {
        if let Ok(file) = OpenOptions::new().write(true).open(&path) {
            return file;
        }
        pause(Duration::from_millis(5));
    }
    panic!("couldn't connect to {path}");
}

// ── names ────────────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_boot_03_the_pipe_and_mutex_are_named_for_the_user_and_session() {
    assert_eq!(pipe_name("me", 2), "Apex.Links.me.2");
    assert_eq!(mutex_name("Apex.Links.me.2"), r"Local\Apex.Links.me.2");
}

#[test]
fn ap_boot_01_a_links_line_breaks_become_spaces() {
    assert_eq!(sanitize("asset://a\r\nb.t"), "asset://a  b.t");
    assert_eq!(sanitize("a\rb\nc"), "a b c");
    assert_eq!(sanitize("plain"), "plain");
}

// ── the pipe ─────────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_boot_01_links_sent_to_a_running_apex_arrive_one_line_each() {
    let name = unique("send");
    let (_listener, rx) = listening(&name);
    let sent = try_forward(
        &["asset://ar_standard.bulletweapon".into(), "asset://x.xmodel?stock=clone&map=zm_a".into()],
        &name,
        || {},
    );
    assert!(sent);
    assert_eq!(got(&rx), "asset://ar_standard.bulletweapon");
    assert_eq!(got(&rx), "asset://x.xmodel?stock=clone&map=zm_a");
    nothing_more(&rx);
}

#[test]
fn ap_boot_01_line_breaks_inside_a_link_do_not_make_two_links() {
    let name = unique("crlf");
    let (_listener, rx) = listening(&name);
    assert!(try_forward(&["asset://a\r\nasset://b.t".into()], &name, || {}));
    assert_eq!(got(&rx), "asset://a  asset://b.t");
    nothing_more(&rx);
}

#[test]
fn ap_boot_01_nothing_to_send_is_not_taken() {
    let started = Instant::now();
    assert!(!try_forward(&[], &unique("none"), || panic!("not connected")));
    assert!(started.elapsed() < Duration::from_millis(200));
}

#[test]
fn ap_boot_01_with_no_running_apex_forwarding_fails_after_the_connect_timeout() {
    let started = Instant::now();
    let mut connected = false;
    assert!(!try_forward(&["asset://a.b".into()], &unique("nobody"), || connected = true));
    let waited = started.elapsed();
    assert!(!connected);
    assert!(waited >= Duration::from_millis(350), "waited {waited:?}: it gives a starting Apex the 400 ms to be ready");
    assert!(waited < Duration::from_secs(3), "waited {waited:?}");
}

#[test]
fn ap_boot_02_the_foreground_hook_runs_once_when_connected_and_before_anything_is_written() {
    let name = unique("hook");
    let (_listener, rx) = listening(&name);
    let mut calls = 0;
    assert!(try_forward(&["asset://a.b".into()], &name, || {
        calls += 1;
        assert!(rx.try_recv().is_err(), "nothing has been sent yet");
    }));
    assert_eq!(calls, 1);
    assert_eq!(got(&rx), "asset://a.b");
}

#[test]
fn ap_boot_03_only_the_first_apex_of_a_user_and_session_listens() {
    let name = unique("owner");
    let (mut first, _rx) = listening(&name);
    let second = listen(&name, |_| {});
    assert!(matches!(second, Err(ListenError::AlreadyListening)), "the second start doesn't listen");
    first.stop();
    // The name is free again once the first is gone.
    let again = listen(&name, |_| {});
    assert!(again.is_ok());
}

#[test]
fn ap_boot_03_a_listener_that_stopped_is_not_reachable() {
    let name = unique("stopped");
    let (mut listener, _rx) = listening(&name);
    let started = Instant::now();
    listener.stop();
    assert!(started.elapsed() < Duration::from_secs(2), "stop ends the wait for a sender");
    listener.stop();
    assert!(!try_forward(&["asset://a.b".into()], &name, || {}));
}

#[test]
fn ap_boot_04_a_listener_is_stopped_by_dropping_it() {
    let name = unique("dropped");
    let (listener, _rx) = listening(&name);
    drop(listener);
    assert!(listen(&name, |_| {}).is_ok(), "the thread is gone and the mutex released");
}

#[test]
fn ap_boot_04_empty_lines_are_ignored() {
    let name = unique("empty");
    let (_listener, rx) = listening(&name);
    let mut sender = connect(&name);
    sender.write_all(b"\n\nasset://a.b\r\n\r\nasset://c.d\n").unwrap();
    drop(sender);
    assert_eq!(got(&rx), "asset://a.b");
    assert_eq!(got(&rx), "asset://c.d");
    nothing_more(&rx);
}

#[test]
fn ap_boot_fix_an_endless_line_is_cut_off_and_does_not_stop_the_next_sender() {
    let name = unique("endless");
    let (_listener, rx) = listening(&name);
    let mut sender = connect(&name);
    // 3 MiB of one line with no ending: the server hangs up on it rather than keep it.
    let chunk = vec![b'z'; 64 * 1024];
    let mut cut_off = false;
    for _ in 0..48 {
        if sender.write_all(&chunk).is_err() {
            cut_off = true;
            break;
        }
    }
    let _ = sender.write_all(b"
asset://after.long
");
    drop(sender);
    assert!(cut_off || rx.recv_timeout(Duration::from_millis(300)).is_err(), "nothing of the long line reaches the window");
    nothing_more(&rx);
    assert!(try_forward(&["asset://next.sender".into()], &name, || {}));
    assert_eq!(got(&rx), "asset://next.sender");
}

#[test]
fn ap_boot_fix_a_line_over_the_cap_is_dropped_and_the_next_one_still_read() {
    let name = unique("overlong");
    let (_listener, rx) = listening(&name);
    let over = "b".repeat(MAX_LINE_BYTES + 1);
    let exactly = "a".repeat(MAX_LINE_BYTES);
    let mut sender = connect(&name);
    sender.write_all(format!("{exactly}
{over}
asset://after.over
").as_bytes()).unwrap();
    drop(sender);
    assert_eq!(got(&rx).len(), MAX_LINE_BYTES);
    assert_eq!(got(&rx), "asset://after.over");
    nothing_more(&rx);
}

#[test]
fn ap_boot_fix_a_sender_that_says_nothing_does_not_hold_up_the_next() {
    let name = unique("silent");
    let (_listener, rx) = listening(&name);
    let _silent = connect(&name);
    let started = Instant::now();
    assert!(try_forward(&["asset://through.the.other".into()], &name, || {}));
    assert_eq!(got(&rx), "asset://through.the.other");
    assert!(started.elapsed() < Duration::from_secs(1), "the second instance served it");
}

#[test]
fn ap_boot_01_a_pipe_a_listener_does_not_own_is_not_sent_to() {
    // No listener of this user: connect_verified has nothing to verify and the sender gives up at the timeout.
    assert!(!try_forward(&["asset://a.b".into()], &unique("stranger"), || panic!("connected")));
}

#[test]
fn ap_boot_04_a_sender_that_drops_mid_message_does_not_end_the_listener() {
    let name = unique("drop");
    let (_listener, rx) = listening(&name);
    let mut sender = connect(&name);
    sender.write_all(b"asset://whole.one\nasset://par").unwrap();
    drop(sender);
    assert_eq!(got(&rx), "asset://whole.one");
    assert_eq!(got(&rx), "asset://par", "what came before the drop is read, as ReadLine does at the end of the stream");
    // And a sender that connects and says nothing.
    drop(connect(&name));
    assert!(try_forward(&["asset://still.here".into()], &name, || {}));
    assert_eq!(got(&rx), "asset://still.here");
}

#[test]
fn ap_boot_04_one_sender_after_another_is_served() {
    let name = unique("serial");
    let (_listener, rx) = listening(&name);
    for i in 0..10 {
        assert!(try_forward(&[format!("asset://n{i}.t")], &name, || {}), "sender {i}");
        assert_eq!(got(&rx), format!("asset://n{i}.t"));
    }
}

#[test]
fn ap_boot_04_senders_at_the_same_time_all_get_through_by_retrying_a_busy_pipe() {
    let name = unique("parallel");
    let (_listener, rx) = listening(&name);
    let senders: Vec<_> = (0..4)
        .map(|i| {
            let name = name.clone();
            std::thread::spawn(move || try_forward(&[format!("asset://p{i}.t")], &name, || {}))
        })
        .collect();
    for sender in senders {
        assert!(sender.join().unwrap());
    }
    let mut seen: Vec<String> = (0..4).map(|_| got(&rx)).collect();
    seen.sort();
    assert_eq!(seen, ["asset://p0.t", "asset://p1.t", "asset://p2.t", "asset://p3.t"]);
}
