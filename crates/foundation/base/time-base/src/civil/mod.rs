//! Proleptic Gregorian calendar conversion for the canonical text form.
//!
//! Uses Howard Hinnant's `days_from_civil`/`civil_from_days` algorithms,
//! restricted to non-negative days (the timestamp range starts at the epoch).
use crate::prelude::*;

use std::fmt;

const MILLIS_PER_DAY: i64 = 86_400_000;

/// Writes `millis` (validated, non-negative) as `YYYY-MM-DDTHH:MM:SS.mmmZ`.
pub(crate) fn write_rfc3339(formatter: &mut fmt::Formatter<'_>, millis: i64) -> fmt::Result {
    let days = millis.div_euclid(MILLIS_PER_DAY);
    let of_day = millis.rem_euclid(MILLIS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    write!(
        formatter,
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        of_day / 3_600_000,
        of_day / 60_000 % 60,
        of_day / 1_000 % 60,
        of_day % 1_000,
    )
}

/// Parses exactly `YYYY-MM-DDTHH:MM:SS.mmmZ` into Unix milliseconds.
pub(crate) fn parse_rfc3339(text: &str) -> Result<i64, Error> {
    let bytes: [u8; 24] = text.as_bytes().try_into().map_err(|_error| invalid())?;
    let [
        y0,
        y1,
        y2,
        y3,
        b'-',
        mo0,
        mo1,
        b'-',
        d0,
        d1,
        b'T',
        h0,
        h1,
        b':',
        mi0,
        mi1,
        b':',
        s0,
        s1,
        b'.',
        f0,
        f1,
        f2,
        b'Z',
    ] = bytes
    else {
        return Err(invalid());
    };
    let year = digits(&[y0, y1, y2, y3])?;
    let month = digits(&[mo0, mo1])?;
    let day = digits(&[d0, d1])?;
    let hour = digits(&[h0, h1])?;
    let minute = digits(&[mi0, mi1])?;
    let second = digits(&[s0, s1])?;
    let milli = digits(&[f0, f1, f2])?;
    if !(1..=12).contains(&month)
        || !(1..=days_in_month(year, month)).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return Err(invalid());
    }
    let days = days_from_civil(year, month, day);
    Ok(days * MILLIS_PER_DAY + ((hour * 60 + minute) * 60 + second) * 1_000 + milli)
}

fn digits(ascii: &[u8]) -> Result<i64, Error> {
    ascii.iter().try_fold(0_i64, |value, digit| {
        if digit.is_ascii_digit() {
            Ok(value * 10 + i64::from(digit - b'0'))
        } else {
            Err(invalid())
        }
    })
}

fn invalid() -> Error {
    time_err!(
        InvalidFormat,
        "timestamp must have the form yyyy-mm-ddThh:mm:ss.sssZ"
    )
}

fn is_leap_year(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let shifted_month = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}
