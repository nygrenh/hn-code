use crate::prelude::*;

use std::{fmt, str::FromStr};

/// A proleptic Gregorian calendar date without a time zone, such as a model's expiry.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CatalogDate {
    year: u16,
    month: u8,
    day: u8,
}

impl CatalogDate {
    /// Validates a date.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidResponse`] when the year is outside
    /// `1..=9999` or the day does not exist. No side effects.
    pub fn try_new(year: u16, month: u8, day: u8) -> Result<Self, Error> {
        if (1..=9999).contains(&year) && (1..=days_in_month(year, month)).contains(&day) {
            Ok(Self { year, month, day })
        } else {
            Err(agent_err!(InvalidResponse, "catalogue date is invalid"))
        }
    }

    /// Returns the year.
    pub const fn year(self) -> u16 {
        self.year
    }

    /// Returns the month, `1..=12`.
    pub const fn month(self) -> u8 {
        self.month
    }

    /// Returns the day of the month.
    pub const fn day(self) -> u8 {
        self.day
    }
}

impl FromStr for CatalogDate {
    type Err = Error;

    /// Parses `YYYY-MM-DD`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidResponse`] for any other shape or an
    /// invalid date. No side effects.
    fn from_str(text: &str) -> Result<Self, Error> {
        let (year, month, day) = split_iso(text.as_bytes())
            .ok_or_else(|| agent_err!(InvalidResponse, "catalogue date is invalid"))?;
        Self::try_new(year, month, day)
    }
}

fn split_iso(bytes: &[u8]) -> Option<(u16, u8, u8)> {
    let [y0, y1, y2, y3, b'-', m0, m1, b'-', d0, d1] = *bytes else {
        return None;
    };
    let year = digits(&[y0, y1, y2, y3])?;
    let month = u8::try_from(digits(&[m0, m1])?).ok()?;
    let day = u8::try_from(digits(&[d0, d1])?).ok()?;
    Some((year, month, day))
}

// Folds ASCII digits into a number; `None` for any other byte.
fn digits(bytes: &[u8]) -> Option<u16> {
    bytes.iter().try_fold(0_u16, |value, &byte| {
        let digit = char::from(byte).to_digit(10)?;
        value
            .checked_mul(10)?
            .checked_add(u16::try_from(digit).ok()?)
    })
}

impl fmt::Display for CatalogDate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:04}-{:02}-{:02}",
            self.year, self.month, self.day
        )
    }
}

impl fmt::Debug for CatalogDate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

const fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => 0,
    }
}
