//! Words and units that may be shown even where data text must not appear.
use crate::prelude::*;

/// Levels, times and results that may be shown even where data text must not appear.
const KNOWN_WORDS: [&str; 34] = [
    "allow",
    "allowed",
    "critical",
    "debug",
    "denied",
    "deny",
    "err",
    "error",
    "errors",
    "exception",
    "fail",
    "failed",
    "failure",
    "false",
    "fatal",
    "ignored",
    "info",
    "none",
    "notice",
    "null",
    "ok",
    "panic",
    "panicked",
    "pass",
    "passed",
    "skipped",
    "success",
    "timeout",
    "trace",
    "traceback",
    "true",
    "warn",
    "warning",
    "warnings",
];
/// Units that may follow a number, plus the letters of ISO timestamps.
const KNOWN_UNITS: [&str; 34] = [
    "%", "b", "bytes", "c", "d", "days", "g", "gb", "gib", "h", "hz", "k", "kb", "kib", "m", "mb",
    "mhz", "mib", "min", "mins", "ms", "ns", "pct", "px", "s", "sec", "secs", "t", "tb", "tib",
    "us", "w", "x", "z",
];

/// Whether a masked token is one of the well-known words, ignoring surrounding punctuation.
pub(crate) fn known_word(token: &str) -> Option<&'static str> {
    let word = token.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    if word.len() > 9 {
        return None;
    }
    KNOWN_WORDS
        .iter()
        .find(|known| known.eq_ignore_ascii_case(word))
        .copied()
}

/// Whether a word marks a line as a result or a problem, which readers look for first.
pub(crate) fn is_signal(word: &str) -> bool {
    !matches!(
        word,
        "allow"
            | "allowed"
            | "debug"
            | "false"
            | "ignored"
            | "info"
            | "none"
            | "notice"
            | "null"
            | "trace"
            | "true"
    )
}

/// The masked token if it holds only numbers, punctuation and well-known units, else `*`.
pub(crate) fn safe_token(mask: &str) -> String {
    if let Some(word) = known_word(mask) {
        return word.to_owned();
    }
    let mut numbers = false;
    for part in mask.split(|c: char| !c.is_ascii_alphabetic() && c != '%') {
        let known = part.is_empty() || KNOWN_UNITS.iter().any(|u| u.eq_ignore_ascii_case(part));
        if !known {
            return "*".to_owned();
        }
    }
    for c in mask.chars() {
        numbers |= c == '#';
        if !(c.is_ascii_alphabetic() || "#%.:+-/".contains(c)) {
            return "*".to_owned();
        }
    }
    // Letters are only a unit when a number comes first; this also drops lone words such as `t`.
    let unit_first = !mask
        .trim_start_matches(['+', '-', '.', ':'])
        .starts_with('#');
    if numbers && !unit_first || !mask.contains(|c: char| c.is_ascii_alphabetic() || c == '#') {
        mask.to_owned()
    } else {
        "*".to_owned()
    }
}
