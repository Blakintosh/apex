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
