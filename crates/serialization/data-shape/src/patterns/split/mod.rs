//! Splits a line into separators and tokens.
use crate::prelude::*;
/// Tokens of a line that are compared; the rest of a longer line is not described.
pub(crate) const MAX_COLUMNS: usize = 24;
/// Separator bytes kept between two tokens.
const MAX_SEPARATOR: usize = 16;

/// The tokens of one line, borrowed from it.
#[derive(Default)]
pub(crate) struct Split<'l> {
    pub(crate) tokens: Vec<&'l str>,
    /// Hash of all separators, which identifies the line's pattern.
    pub(crate) key: u64,
    /// The line has more tokens than were split.
    pub(crate) cut: bool,
}

fn is_separator(byte: u8) -> bool {
    byte.is_ascii_whitespace() || b"=,;|\"()[]{}".contains(&byte)
}

/// Calls `each` with every separator and the token after it.
///
/// Runs of spaces count as one, except at the start, where they are the indentation.
fn parts<'l>(line: &'l str, mut each: impl FnMut(&'l str, &'l str)) -> bool {
    let bytes = line.as_bytes();
    let (mut at, mut columns) = (0, 0);
    while at < bytes.len() {
        let rest = bytes.get(at..).unwrap_or_default();
        let token = at + rest.iter().take_while(|b| is_separator(**b)).count();
        let rest = bytes.get(token..).unwrap_or_default();
        let end = token + rest.iter().take_while(|b| !is_separator(**b)).count();
        each(
            line.get(at..token).unwrap_or_default(),
            line.get(token..end).unwrap_or_default(),
        );
        at = end;
        columns += 1;
        if columns == MAX_COLUMNS {
            return at < bytes.len();
        }
    }
    false
}

/// The separator with later spaces squeezed and its length limited.
fn squeeze(separator: &str, first: bool, mut push: impl FnMut(u8)) {
    let (mut last, mut len) = (0, 0);
    for byte in separator.bytes() {
        if !(byte == b' ' && last == b' ' && !first) && len < MAX_SEPARATOR {
            push(byte);
            len += 1;
        }
        last = byte;
    }
}

impl<'l> Split<'l> {
    pub(crate) fn read(&mut self, line: &'l str) {
        self.tokens.clear();
        let mut hash = Hash::new();
        let tokens = &mut self.tokens;
        self.cut = parts(line, |separator, token| {
            squeeze(separator, tokens.is_empty(), |byte| hash.byte(byte));
            hash.byte(0);
            if !token.is_empty() {
                tokens.push(token);
            }
        });
        self.key = hash.finish();
    }
}

/// The separators of a line, one before each token and one after the last.
pub(crate) fn separators(line: &str) -> Vec<Box<str>> {
    let mut out = Vec::new();
    let mut ended = false;
    parts(line, |separator, token| {
        let mut text = Vec::new();
        squeeze(separator, out.is_empty(), |byte| text.push(byte));
        out.push(String::from_utf8_lossy(&text).into());
        ended = token.is_empty();
    });
    if !ended {
        out.push("".into());
    }
    out
}
