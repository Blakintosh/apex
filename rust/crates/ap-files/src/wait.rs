//! The clock and the waits the save's swap retries with. The swap backs off while another program (an antivirus
//! scanner, an indexer, a linker) briefly holds the file; the real waits park the saving thread, and tests swap in a
//! virtual clock so a one-second retry budget costs nothing and can be stepped through exactly.

use std::thread;
use std::time::{Duration, Instant};

/// A clock and a way to let time pass.
pub trait Waiter: Send + Sync {
    /// The current time on this clock.
    fn now(&self) -> Instant;

    /// Lets `duration` pass on this clock before returning.
    fn wait(&self, duration: Duration);
}

/// The real clock: [`Waiter::wait`] parks the calling thread until the time is up (an early unpark parks again).
#[derive(Clone, Copy, Debug, Default)]
pub struct ThreadWaiter;

impl Waiter for ThreadWaiter {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wait(&self, duration: Duration) {
        let end = Instant::now() + duration;
        loop {
            let now = Instant::now();
            if now >= end {
                return;
            }
            thread::park_timeout(end - now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_real_wait_lets_the_time_pass() {
        let start = Instant::now();
        ThreadWaiter.wait(Duration::from_millis(30));
        assert!(start.elapsed() >= Duration::from_millis(30));
        // An unpark mid-wait doesn't cut it short.
        let me = thread::current();
        let start = Instant::now();
        let waker = thread::spawn(move || me.unpark());
        ThreadWaiter.wait(Duration::from_millis(30));
        waker.join().unwrap();
        assert!(start.elapsed() >= Duration::from_millis(30));
    }
}
