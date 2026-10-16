//! Rows AP-BOOT-01..04 and AP-LIB-15: forwarding `asset://` links to the running Apex. Every pipe and mutex here has a
//! name no other test or process uses; nothing touches a real Apex's `Apex.Links.<user>.<session>`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "tests")]

use std::io::Cursor;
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

fn read_all(bytes: &[u8]) -> Vec<String> {
    let mut links = Vec::new();
    read_links(Cursor::new(bytes), |l| links.push(l));
    links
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

// ── the reader ───────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn ap_boot_04_lines_end_at_cr_lf_or_crlf_and_empty_lines_are_ignored() {
    assert_eq!(read_all(b"a\rb\r\nc\n\n\nd\r\r\ne"), ["a", "b", "c", "d", "e"]);
    assert_eq!(read_all(b""), Vec::<String>::new());
    assert_eq!(read_all(b"\n\r\n\r"), Vec::<String>::new());
}

#[test]
fn ap_boot_04_a_last_line_without_a_line_ending_still_counts() {
    assert_eq!(read_all(b"asset://a.b\nasset://c.d"), ["asset://a.b", "asset://c.d"]);
}

#[test]
fn ap_boot_04_a_crlf_split_across_two_reads_is_one_ending() {
    // A one-byte buffer puts CR and LF in different fills.
    let mut links = Vec::new();
    read_links(BufReader::with_capacity(1, Cursor::new(b"a\r\nb\r\n\r\nc".to_vec())), |l| links.push(l));
    assert_eq!(links, ["a", "b", "c"]);
}

#[test]
fn ap_boot_04_at_most_64_lines_are_read_and_empty_ones_count() {
    let many: String = (0..70).map(|i| format!("l{i}\n")).collect();
    let read = read_all(many.as_bytes());
    assert_eq!(read.len(), MAX_LINES);
    assert_eq!(read.last().map(String::as_str), Some("l63"));
    let padded = format!("{}after\n", "\n".repeat(MAX_LINES));
    assert!(read_all(padded.as_bytes()).is_empty(), "64 empty lines use the allowance up");
    let padded = format!("{}last\nnot\n", "\n".repeat(MAX_LINES - 1));
    assert_eq!(read_all(padded.as_bytes()), ["last"]);
}

#[test]
fn ap_boot_04_invalid_utf8_is_replaced_and_a_leading_byte_order_mark_skipped() {
    assert_eq!(read_all(b"a\xFFb\n"), ["a\u{fffd}b"]);
    assert_eq!(read_all("\u{feff}asset://x.y\n\u{feff}z".as_bytes()), ["asset://x.y", "\u{feff}z"]);
    assert_eq!(read_all("caf\u{e9}\n".as_bytes()), ["caf\u{e9}"]);
}

#[test]
fn ap_boot_fix_a_line_over_the_cap_is_dropped_and_the_next_one_still_read() {
    let exactly = "a".repeat(MAX_LINE_BYTES);
    let over = "b".repeat(MAX_LINE_BYTES + 1);
    let huge = "c".repeat(8 * 1024 * 1024);
    let input = format!("{exactly}\n{over}\n{huge}\nafter\n{over}");
    let read = read_all(input.as_bytes());
    assert_eq!(read.len(), 2, "the three long lines and the unfinished one are gone");
    assert_eq!(read[0].len(), MAX_LINE_BYTES);
    assert_eq!(read[1], "after");
}

#[test]
fn ap_boot_fix_a_line_over_the_cap_is_never_kept_whole() {
    // A long line arriving in small pieces must not grow a buffer past the cap while it is skipped.
    struct Endless(u64);
    impl std::io::Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0 == 0 {
                return Ok(0);
            }
            let n = buf.len().min(usize::try_from(self.0).unwrap());
            buf[..n].fill(b'x');
            self.0 -= n as u64;
            Ok(n)
        }
    }
    let mut lines = Lines { reader: BufReader::with_capacity(1024, Endless(64 * 1024 * 1024)), skip_lf: false };
    let line = lines.next_line().unwrap();
    assert!(line.overlong);
    assert!(line.bytes.is_empty(), "nothing of it is kept");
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
fn ap_boot_04_at_most_64_lines_are_taken_from_one_connection() {
    let name = unique("limit");
    let (_listener, rx) = listening(&name);
    let links: Vec<String> = (0..70).map(|i| format!("asset://l{i}.t")).collect();
    assert!(try_forward(&links, &name, || {}));
    for i in 0..MAX_LINES {
        assert_eq!(got(&rx), format!("asset://l{i}.t"));
    }
    nothing_more(&rx);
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
fn ap_boot_fix_an_endless_line_does_not_stop_the_next_sender() {
    let name = unique("endless");
    let (_listener, rx) = listening(&name);
    let mut sender = connect(&name);
    // 3 MiB of one line, then a real link on the same connection.
    let chunk = vec![b'z'; 64 * 1024];
    for _ in 0..48 {
        sender.write_all(&chunk).unwrap();
    }
    sender.write_all(b"\nasset://after.long\n").unwrap();
    drop(sender);
    assert_eq!(got(&rx), "asset://after.long", "the long line is gone, the link after it is not");
    nothing_more(&rx);
    assert!(try_forward(&["asset://next.sender".into()], &name, || {}));
    assert_eq!(got(&rx), "asset://next.sender");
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
