// Time source abstraction for Unix epoch timestamps written by every repository.
// Repositories read time through `Clock` so lease expiry, heartbeats, and ordering are
// judged by one authoritative server clock. Tests substitute a manual clock to simulate
// clock jumps and lease expiry without sleeping.

use std::time::{SystemTime, UNIX_EPOCH};

/// `Clock` supplies the current time as Unix epoch seconds.
pub trait Clock {
    fn now(&self) -> i64;
}

/// `SystemClock` reads the operating system wall clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before Unix epoch")
            .as_secs() as i64
    }
}

/// Shared `SystemClock` instance used by repository constructors without an explicit clock.
pub static SYSTEM: SystemClock = SystemClock;
