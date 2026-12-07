//! Untrusted provider error text, bounded and sanitised for quoting.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use std::{error::Error as StdError, fmt};

/// Longest [`ProviderDetail`], in bytes; matches `TurnFinished.provider_detail`.
pub const MAX_PROVIDER_DETAIL_BYTES: usize = 512;

const CUT_MARK: char = '…';
const KEY_PREFIX: &str = "sk-";
const REDACTED_KEY: &str = "sk-[redacted]";
// Shorter `sk-` words are ordinary text, not keys.
const MIN_KEY_BYTES: usize = 12;

/// A provider's own error text: untrusted, shown only as a quoted detail.
///
/// Never an error message or a classification. Control and invisible format
/// characters become spaces, whitespace runs collapse, `sk-` key-like words are
/// redacted and the text is cut to [`MAX_PROVIDER_DETAIL_BYTES`]. Adapters
/// attach it as an error source; [`ProviderDetail::find`] recovers it.
#[derive(Clone, Eq, PartialEq)]
pub struct ProviderDetail(String);

impl ProviderDetail {
    /// Sanitises `text`; `None` when nothing printable remains.
    pub fn sanitised(text: &str) -> Option<Self> {
        let mut words = Vec::new();
        let mut word = String::new();
        for character in text.chars() {
            if character.is_whitespace() || character.is_control() || is_invisible(character) {
                flush(&mut word, &mut words);
            } else {
                word.push(character);
            }
        }
        flush(&mut word, &mut words);
        let joined = words.join(" ");
        if joined.is_empty() {
            return None;
        }
        Some(Self(cut(&joined)))
    }

    /// The first detail in `error`'s source chain, including `error` itself.
    pub fn find<'a>(error: &'a (dyn StdError + 'static)) -> Option<&'a Self> {
        let mut next = Some(error);
        while let Some(current) = next {
            if let Some(detail) = current.downcast_ref::<Self>() {
                return Some(detail);
            }
            next = current.source();
        }
        None
    }

    /// Borrows the text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for ProviderDetail {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<ProviderDetail> for String {
    fn from(value: ProviderDetail) -> Self {
        value.0
    }
}

// Untrusted text stays out of debug output; callers quote it deliberately.
impl fmt::Debug for ProviderDetail {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ProviderDetail({} bytes)", self.0.len())
    }
}

impl fmt::Display for ProviderDetail {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl StdError for ProviderDetail {}

fn flush(word: &mut String, words: &mut Vec<String>) {
    if word.is_empty() {
        return;
    }
    let taken = std::mem::take(word);
    let start = taken.find(KEY_PREFIX);
    let redact = start.is_some_and(|start| {
        let leading = taken.get(..start).unwrap_or_default();
        !leading.chars().any(char::is_alphanumeric) && taken.len() - start >= MIN_KEY_BYTES
    });
    match (redact, start) {
        (true, Some(start)) => {
            words.push(format!(
                "{}{REDACTED_KEY}",
                taken.get(..start).unwrap_or_default()
            ));
        }
        _ => words.push(taken),
    }
}

/// Bidi overrides, zero-width characters and the byte-order mark.
fn is_invisible(character: char) -> bool {
    matches!(
        character,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}'
    )
}

fn cut(text: &str) -> String {
    if text.len() <= MAX_PROVIDER_DETAIL_BYTES {
        return text.to_owned();
    }
    let room = MAX_PROVIDER_DETAIL_BYTES - CUT_MARK.len_utf8();
    let mut out = String::with_capacity(MAX_PROVIDER_DETAIL_BYTES);
    for character in text.chars() {
        if out.len() + character.len_utf8() > room {
            break;
        }
        out.push(character);
    }
    out.push(CUT_MARK);
    out
}
