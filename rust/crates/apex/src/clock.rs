//! The app's monotonic clock in milliseconds: what undo coalescing (AP-UNDO-02) and placement ordering are timed by.
//! The model never reads a clock; the app passes it this.

use std::sync::OnceLock;
use std::time::Instant;

use ap_model::record::Timestamp;

static START: OnceLock<Instant> = OnceLock::new();

/// Milliseconds since the app first asked.
#[allow(
    clippy::disallowed_methods,
    reason = "the one place the app reads the clock; everything else takes a Timestamp"
)]
pub fn now() -> Timestamp {
    let start = *START.get_or_init(Instant::now);
    Timestamp(u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX))
}

/// One line of the launch's timeline, `<ms since the app started>\t<event>`, appended to the file `APEX_BOOT_LOG`
/// names (nothing without it): how long a launch took to reach each point, on the user's own install.
#[allow(clippy::disallowed_methods, reason = "the app's clock, as `now` reads it")]
pub fn mark(event: &str) {
    static LOG: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    let log = LOG.get_or_init(|| std::env::var_os("APEX_BOOT_LOG").filter(|v| !v.is_empty()).map(Into::into));
    let Some(path) = log else { return };
    let at = START.get_or_init(Instant::now).elapsed();
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write as _;
        writeln!(file, "{:.1}\t{event}", at.as_secs_f64() * 1000.0).ok();
    }
}

/// The wall clock: what recents are stamped with and a backup's time is read against. The app's one read of it.
#[allow(clippy::disallowed_methods, reason = "the one place the app reads the wall clock")]
pub fn wall_now() -> std::time::SystemTime {
    std::time::SystemTime::now()
}
