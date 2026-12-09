// `time.rs` defines `Clock`, the Unix epoch time source every repository reads, so one
// server clock judges lease expiry, heartbeats, and ordering. Tests substitute a manual
// clock to simulate clock jumps and lease expiry without sleeping.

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

/// `SYSTEM` is the `SystemClock` that repository `new` constructors use.
pub static SYSTEM: SystemClock = SystemClock;
