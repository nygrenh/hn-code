use crate::prelude::*;

/// The longest decimal text [`PicoUsd::parse_decimal`] and [`Price::parse`] accept.
pub const MAX_DECIMAL_BYTES: usize = 64;

/// Picodollars per dollar.
pub(crate) const PICO_PER_USD: u64 = 1_000_000_000_000;

const PICO_DIGITS: i32 = 12;
// Exponents beyond this are clamped; the text length bound keeps digit counts far below it.
const EXPONENT_CLAMP: i32 = 10_000;
// A digit run longer than this is at least 10^20, which exceeds `u64::MAX`.
const MAX_U64_DIGITS: usize = 20;

/// A parsed decimal magnitude in picodollars.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Decimal {
    pub(crate) negative: bool,
    pub(crate) pico: u64,
    /// No nonzero digit was rounded away.
    pub(crate) exact: bool,
}

/// Parses `[-]digits[.digits][e[+-]digits]` (or `.digits`) into picodollars,
/// rounding half-up below one picodollar.
pub(crate) fn parse(text: &str) -> Result<Decimal, Error> {
    if text.len() > MAX_DECIMAL_BYTES {
        return Err(money_err!(TooLong, "decimal text is too long"));
    }
    let bytes = text.as_bytes();
    let (negative, rest) = match bytes.split_first() {
        Some((b'-', rest)) => (true, rest),
        _ => (false, bytes),
    };
    let (integer, rest) = split_digits(rest);
    let (fraction, rest) = match rest.split_first() {
        Some((b'.', rest)) => split_digits(rest),
        _ => (&[][..], rest),
    };
    if integer.is_empty() && fraction.is_empty() {
        return Err(invalid());
    }
    let exponent = match rest.split_first() {
        None => 0,
        Some((b'e' | b'E', rest)) => parse_exponent(rest)?,
        Some(_) => return Err(invalid()),
    };

    let fraction_len = i32::try_from(fraction.len())
        .map_err(|error| money_err!(InvalidFormat, "invalid decimal text", error))?;
    let scale = exponent - fraction_len + PICO_DIGITS;
    let digits: Vec<u8> = integer
        .iter()
        .chain(fraction)
        .copied()
        .skip_while(|digit| *digit == b'0')
        .collect();
    let (pico, exact) = scale_digits(&digits, scale)?;
    Ok(Decimal {
        negative,
        pico,
        exact,
    })
}

fn invalid() -> Error {
    money_err!(InvalidFormat, "invalid decimal text")
}

fn out_of_range() -> Error {
    money_err!(OutOfRange, "amount exceeds the supported range")
}

fn split_digits(bytes: &[u8]) -> (&[u8], &[u8]) {
    let end = bytes
        .iter()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(bytes.len());
    bytes.split_at(end)
}

fn parse_exponent(bytes: &[u8]) -> Result<i32, Error> {
    let (negative, rest) = match bytes.split_first() {
        Some((b'-', rest)) => (true, rest),
        Some((b'+', rest)) => (false, rest),
        _ => (false, bytes),
    };
    let (digits, trailing) = split_digits(rest);
    if digits.is_empty() || !trailing.is_empty() {
        return Err(invalid());
    }
    let magnitude = digits.iter().fold(0_i32, |value, digit| {
        (value * 10 + i32::from(digit - b'0')).min(EXPONENT_CLAMP)
    });
    Ok(if negative { -magnitude } else { magnitude })
}

/// Returns `digits × 10^scale`, rounded half-up, and whether no nonzero digit was dropped.
fn scale_digits(digits: &[u8], scale: i32) -> Result<(u64, bool), Error> {
    if digits.is_empty() {
        return Ok((0, true));
    }
    let shift = usize::try_from(scale.unsigned_abs())
        .map_err(|error| money_err!(OutOfRange, "amount exceeds the supported range", error))?;
    let (kept, dropped) = if scale >= 0 {
        (digits, &[][..])
    } else if shift >= digits.len() {
        (&[][..], digits)
    } else {
        digits.split_at(digits.len() - shift)
    };
    let zeros = if scale >= 0 { shift } else { 0 };
    if kept.len() + zeros > MAX_U64_DIGITS {
        return Err(out_of_range());
    }
    let mut value = kept
        .iter()
        .chain(std::iter::repeat_n(&b'0', zeros))
        .fold(0_u128, |value, digit| value * 10 + u128::from(digit - b'0'));
    // Only the first dropped digit decides half-up; an implicit leading zero rounds down.
    let rounds_up =
        scale < 0 && shift <= digits.len() && dropped.first().is_some_and(|d| *d >= b'5');
    if rounds_up {
        value += 1;
    }
    let exact = dropped.iter().all(|digit| *digit == b'0');
    let value = u64::try_from(value)
        .map_err(|error| money_err!(OutOfRange, "amount exceeds the supported range", error))?;
    Ok((value, exact))
}
