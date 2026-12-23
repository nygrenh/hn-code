//! Masks, classes and safe words: what a piece of text looks like without its content.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;
pub(crate) mod hash;
pub(crate) mod words;

/// Stands for a masked long id inside a mask.
pub(crate) const ID: u8 = 1;
/// Marks a token that was cut.
pub(crate) const CUT: u8 = 2;
/// Bytes of a token that are looked at.
pub(crate) const TOKEN_BYTES: usize = 48;

/// How much of a text is kept, from everything to only its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Level {
    Raw,
    /// Digit runs become `#`, long ids one placeholder.
    Mask,
    /// Letter runs also become `*`.
    Form,
    /// One of a few kinds: `#`, `#*`, `*`, id, punctuation or empty.
    Class,
}

impl Level {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Raw => Self::Mask,
            Self::Mask => Self::Form,
            Self::Form | Self::Class => Self::Class,
        }
    }
}

/// Feeds the bytes of `token` at `level` to `emit`. Masking an already masked text changes nothing.
#[inline]
pub(crate) fn emit(level: Level, token: &str, mut emit: impl FnMut(u8)) {
    let (shown, cut) = clip(token, TOKEN_BYTES);
    match level {
        Level::Raw => shown.bytes().for_each(&mut emit),
        Level::Class => {
            emit(class(shown));
            return;
        }
        Level::Mask | Level::Form => {
            let id = id_range(shown.as_bytes());
            let (mut last, mut at) = (0u8, 0);
            for byte in shown.bytes() {
                let inside = id.is_some_and(|(from, to)| (from..to).contains(&at));
                at += 1;
                let code = if inside {
                    ID
                } else if byte.is_ascii_digit() {
                    b'0'
                } else if level == Level::Form && is_letter(byte) {
                    b'a'
                } else {
                    byte
                };
                let run = matches!((code, level), (ID | b'0', _) | (b'a', Level::Form));
                if !(run && code == last) {
                    emit(match code {
                        b'0' => b'#',
                        b'a' if level == Level::Form => b'*',
                        other => other,
                    });
                }
                last = if run { code } else { 0 };
            }
        }
    }
    if cut {
        emit(CUT);
    }
}

/// The class byte: `#` number, `u` number with a unit, `*` text, `ID`, `.` punctuation, `0` empty.
fn class(text: &str) -> u8 {
    if let Some((from, to)) = id_range(text.as_bytes())
        && to - from == text.len()
    {
        return ID;
    }
    let (mut words, mut numbers, mut signs, mut spaces, mut number_first) = (0, 0, 0, 0, false);
    let mut last = 0;
    for byte in text.bytes() {
        let kind = match byte {
            b'0'..=b'9' => 1,
            b if is_letter(b) => 2,
            b'#' => 3,
            b'*' | ID | CUT => 4,
            b' ' => 5,
            _ => 6,
        };
        if kind != last || kind > 2 {
            match kind {
                1 | 3 => {
                    number_first |= words == 0;
                    numbers += 1;
                }
                2 | 4 => words += 1,
                5 => spaces += 1,
                _ => signs += 1,
            }
        }
        last = kind;
    }
    match (words, numbers) {
        (0, 0) if signs > 0 => b'.',
        (0, 0) => b'0',
        (0, _) => b'#',
        (1, 1..) if number_first && spaces <= 1 => b'u',
        _ => b'*',
    }
}

/// How a class byte reads in a line pattern.
pub(crate) fn class_pattern(class: &str) -> &'static str {
    match class.as_bytes().first() {
        Some(b'#') => "#",
        Some(b'u') => "#*",
        Some(&ID) => "<id>",
        Some(b'.') => "<sign>",
        Some(b'0') => "",
        _ => "*",
    }
}

/// How a class byte reads in prose.
pub(crate) fn class_name(class: &str) -> &'static str {
    match class.as_bytes().first() {
        Some(b'#') => "number",
        Some(b'u') => "number with unit",
        Some(&ID) => "id",
        Some(b'.') => "punctuation",
        Some(b'0') => "empty",
        _ => "text",
    }
}

#[inline]
pub(crate) fn is_letter(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte >= 0x80
}

/// The range of a long random-looking id inside a token, without surrounding punctuation.
fn id_range(token: &[u8]) -> Option<(usize, usize)> {
    if token.len() < 7 {
        return None;
    }
    let from = token.iter().position(u8::is_ascii_alphanumeric)?;
    let to = token.iter().rposition(u8::is_ascii_alphanumeric)? + 1;
    let core = token.get(from..to)?;
    if core.len() < 7 {
        return None;
    }
    let digits = core.iter().filter(|b| b.is_ascii_digit()).count();
    if digits == 0 || digits == core.len() {
        return None;
    }
    let hex = core.strip_prefix(b"0x").unwrap_or(core);
    let short_hex = hex.iter().all(u8::is_ascii_hexdigit);
    let long = core.len() >= 20
        && digits * 6 >= core.len()
        && core.iter().any(u8::is_ascii_alphabetic)
        && core
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-_+".contains(b));
    (short_hex || long).then_some((from, to))
}

/// The longest prefix of whole characters within `limit` bytes, and whether anything was cut.
#[inline]
pub(crate) fn clip(text: &str, limit: usize) -> (&str, bool) {
    if text.len() <= limit {
        return (text, false);
    }
    (
        text.get(..text.floor_char_boundary(limit))
            .unwrap_or_default(),
        true,
    )
}
