//! Times as people read them: relative when near, else a date in UTC.
use crate::prelude::*;

use client_state::re_exports::Timestamp;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// `at` relative to `now`: "just now", "5 min ago", "in 14 min", else "Nov 30, 21:04 UTC".
pub(crate) fn when(at: Timestamp, now: Timestamp) -> String {
    let delta = at.unix_millis().saturating_sub(now.unix_millis());
    let span = delta.abs();
    let future = delta > 0;
    let amount = |n: i64, unit: &str| {
        if future {
            format!("in {n} {unit}")
        } else {
            format!("{n} {unit} ago")
        }
    };
    match span {
        s if s < MINUTE => String::from(if future {
            "in under a minute"
        } else {
            "just now"
        }),
        s if s < HOUR => amount(s / MINUTE, "min"),
        s if s < DAY => amount(s / HOUR, "h"),
        _ => absolute(at),
    }
}

/// "expires in 14 min", or "expired" once past.
pub(crate) fn expires(at: Timestamp, now: Timestamp) -> String {
    if at.unix_millis() <= now.unix_millis() {
        String::from("expired")
    } else {
        format!("expires {}", when(at, now))
    }
}

/// [`when`] against the clock; the absolute form if the clock is unreadable.
pub(crate) fn ago(at: Timestamp) -> String {
    Timestamp::now().map_or_else(|_| absolute(at), |now| when(at, now))
}

/// [`expires`] against the clock.
pub(crate) fn expiry(at: Timestamp) -> String {
    Timestamp::now().map_or_else(|_| absolute(at), |now| expires(at, now))
}

/// "Nov 30, 21:04 UTC".
pub(crate) fn absolute(at: Timestamp) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let millis = at.unix_millis();
    let days = millis.div_euclid(DAY);
    let rest = millis.rem_euclid(DAY);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let name = usize::try_from(month - 1)
        .ok()
        .and_then(|i| MONTHS.get(i))
        .copied()
        .unwrap_or("?");
    format!(
        "{name} {day}, {:02}:{:02} UTC",
        rest / HOUR,
        rest % HOUR / MINUTE
    )
}
