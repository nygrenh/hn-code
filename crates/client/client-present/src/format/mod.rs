//! Formatting against time and an offset provided by the caller.
use crate::prelude::*;

use time::OffsetDateTime;
use time_base::Timestamp;

const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

/// Formats a count with its singular or plural noun.
pub fn plural(count: u64, singular: &str, plural: &str) -> String {
    let noun = if count == 1 { singular } else { plural };
    format!("{count} {noun}")
}

/// What a turn changed in the project folder.
pub fn files_changed(files: u32, insertions: u32, deletions: u32) -> String {
    let files = plural(u64::from(files), "file", "files");
    format!("{files} changed, +{insertions} -{deletions}")
}

/// Formats a byte count using binary units.
pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 6] = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let mut unit = 1_u64;
    let mut chosen = None;
    for label in UNITS {
        if count / unit < 1_024 {
            break;
        }
        unit *= 1_024;
        chosen = Some(label);
    }
    match chosen {
        Some(label) => {
            let tenths = ((count % unit) * 10 + unit / 2) / unit;
            format!("{}.{:01} {label}", count / unit + tenths / 10, tenths % 10)
        }
        None => plural(count, "byte", "bytes"),
    }
}

/// Formats a count of Unicode scalar values.
pub fn chars(count: u64) -> String {
    plural(count, "character", "characters")
}

/// Formats a duration given in milliseconds.
pub fn duration(ms: u64) -> String {
    match ms {
        0..1_000 => format!("{ms}ms"),
        1_000..60_000 => format!("{}.{}s", ms / 1_000, (ms % 1_000) / 100),
        MINUTE..HOUR => format!("{}m{:02}s", ms / MINUTE, (ms % MINUTE) / 1_000),
        _ => format!(
            "{}h{:02}m{:02}s",
            ms / HOUR,
            (ms % HOUR) / MINUTE,
            (ms % MINUTE) / 1_000
        ),
    }
}

/// Describes the distance from `now` in either direction.
pub fn ago(now: Timestamp, at: Timestamp) -> String {
    let delta = at.unix_millis() - now.unix_millis();
    let span = delta.unsigned_abs();
    let amount = match span {
        s if s < MINUTE => {
            return String::from(if delta > 0 {
                "in under a minute"
            } else {
                "just now"
            });
        }
        s if s < HOUR => plural(s / MINUTE, "minute", "minutes"),
        s if s < DAY => plural(s / HOUR, "hour", "hours"),
        s => plural(s / DAY, "day", "days"),
    };
    if delta > 0 {
        format!("in {amount}")
    } else {
        format!("{amount} ago")
    }
}

/// Formats a nearby time relatively and an older one as a local date and time.
pub fn when(now: Timestamp, at: Timestamp, offset: UtcOffset) -> String {
    if at.unix_millis().abs_diff(now.unix_millis()) < DAY {
        ago(now, at)
    } else {
        absolute(at, offset)
    }
}

/// Describes an expiration relative to `now` or provides its local date.
pub fn expires(now: Timestamp, at: Timestamp, offset: UtcOffset) -> String {
    if at <= now {
        String::from("Expired")
    } else if at.unix_millis().abs_diff(now.unix_millis()) < DAY {
        format!("Expires {}", ago(now, at))
    } else {
        format!("Expires on {}", absolute(at, offset))
    }
}

/// Displays a timestamp in the supplied offset, independent of the system clock.
pub fn absolute(at: Timestamp, offset: UtcOffset) -> String {
    let nanos = i128::from(at.unix_millis()) * 1_000_000;
    let Some(local) = OffsetDateTime::from_unix_timestamp_nanos(nanos)
        .ok()
        .and_then(|utc| utc.checked_to_offset(offset))
    else {
        return at.to_string();
    };
    let date = local.date();
    let clock = local.time();
    let month = match date.month() {
        time::Month::January => "Jan",
        time::Month::February => "Feb",
        time::Month::March => "Mar",
        time::Month::April => "Apr",
        time::Month::May => "May",
        time::Month::June => "Jun",
        time::Month::July => "Jul",
        time::Month::August => "Aug",
        time::Month::September => "Sep",
        time::Month::October => "Oct",
        time::Month::November => "Nov",
        time::Month::December => "Dec",
    };
    let zone = if offset == UtcOffset::UTC {
        String::from("UTC")
    } else {
        let total = offset.whole_seconds().unsigned_abs();
        let sign = if offset.is_negative() { '-' } else { '+' };
        let hours = total / 3_600;
        let minutes = total % 3_600 / 60;
        let seconds = total % 60;
        if seconds == 0 {
            format!("UTC{sign}{hours:02}:{minutes:02}")
        } else {
            format!("UTC{sign}{hours:02}:{minutes:02}:{seconds:02}")
        }
    };
    format!(
        "{month} {}, {}, {:02}:{:02} {zone}",
        date.day(),
        date.year(),
        clock.hour(),
        clock.minute()
    )
}
