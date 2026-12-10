//! `time.rs` defines [`Clock`], the Unix epoch time source every repository reads, so one
//! server clock judges lease expiry, heartbeats, and ordering. Tests substitute a manual
//! clock to simulate clock jumps and lease expiry without sleeping.

use std::time::{SystemTime, UNIX_EPOCH};

/// [`Clock`] supplies the current time as Unix epoch seconds.
pub trait Clock {
    /// Returns the current time in whole seconds since the Unix epoch.
    fn now(&self) -> i64;
}

/// [`SystemClock`] reads the operating system wall clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before Unix epoch")
            .as_secs() as i64
    }
}

/// `SYSTEM` is the [`SystemClock`] that repository `new` constructors use.
pub static SYSTEM: SystemClock = SystemClock;

/// Formats Unix epoch seconds as UTC minutes, such as "2023-11-14 22:13".
pub fn format_utc(secs: i64) -> String {
    let (days, secs_of_day) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Converts days since 1970-01-01 to a civil date (Howard Hinnant's `civil_from_days`).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        secs_of_day / 3_600,
        secs_of_day % 3_600 / 60
    )
}
