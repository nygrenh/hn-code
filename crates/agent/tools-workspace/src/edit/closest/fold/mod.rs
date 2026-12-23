//! Reading a text without the details that often differ between a file and a copy of it.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

/// A detail that [`Fold`] leaves out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Detail {
    Whitespace,
    Quotes,
    Dashes,
    Escapes,
}

impl Detail {
    pub(super) const ALL: [Self; 4] = [Self::Whitespace, Self::Quotes, Self::Dashes, Self::Escapes];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Whitespace => "whitespace",
            Self::Quotes => "quotes",
            Self::Dashes => "dashes",
            Self::Escapes => "backslash escapes",
        }
    }
}

/// One character that is left, and the bytes it stands for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Piece {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) character: char,
}

/// The characters of a text without any [`Detail`] but `keep`.
pub(super) struct Fold<'a> {
    text: &'a str,
    at: usize,
    keep: Option<Detail>,
}

impl<'a> Fold<'a> {
    pub(super) const fn new(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            keep: None,
        }
    }

    pub(super) const fn keeping(text: &'a str, keep: Detail) -> Self {
        Self {
            text,
            at: 0,
            keep: Some(keep),
        }
    }

    pub(super) fn text(self) -> String {
        self.map(|piece| piece.character).collect()
    }

    fn drops(&self, detail: Detail) -> bool {
        self.keep != Some(detail)
    }
}

impl Iterator for Fold<'_> {
    type Item = Piece;

    fn next(&mut self) -> Option<Piece> {
        loop {
            let start = self.at;
            let mut character = self.text.get(start..)?.chars().next()?;
            self.at += character.len_utf8();
            if character == '\\' && self.drops(Detail::Escapes) {
                // A backslash that escapes nothing known is left out alone.
                let Some((escaped, length)) = self.text.get(self.at..).and_then(unescape) else {
                    continue;
                };
                character = escaped;
                self.at += length;
            }
            let character = match character {
                _ if is_space(character) && self.drops(Detail::Whitespace) => continue,
                '"' | '`' | '\u{2018}'..='\u{201f}' | '\u{2032}' | '\u{2033}'
                    if self.drops(Detail::Quotes) =>
                {
                    '\''
                }
                '\u{2010}'..='\u{2015}' | '\u{2212}' if self.drops(Detail::Dashes) => '-',
                other => other,
            };
            return Some(Piece {
                start,
                end: self.at,
                character,
            });
        }
    }
}

/// Whether `character` is whitespace or has no width.
pub(super) fn is_space(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\u{200b}' | '\u{feff}')
}

/// Reads what follows a backslash: the character it means, and how many bytes that took.
fn unescape(rest: &str) -> Option<(char, usize)> {
    let hex = |digits: &str| char::from_u32(u32::from_str_radix(digits, 16).ok()?);
    match rest.chars().next()? {
        'n' => Some(('\n', 1)),
        'r' => Some(('\r', 1)),
        't' => Some(('\t', 1)),
        'x' => Some((hex(rest.get(1..3)?)?, 3)),
        'u' => match rest.get(1..)?.strip_prefix('{') {
            Some(inside) => {
                let end = inside.bytes().take(7).position(|byte| byte == b'}')?;
                Some((hex(inside.get(..end)?)?, end + 3))
            }
            None => Some((hex(rest.get(1..5)?)?, 5)),
        },
        _ => None,
    }
}
