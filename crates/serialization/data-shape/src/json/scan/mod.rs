//! A JSON tokenizer without recursion that can stop at a byte limit.
use crate::prelude::*;

use crate::budget::CHUNK;
use memchr::memchr2;

/// Open containers that are followed; deeper text is not read as JSON.
const MAX_NESTING: usize = 512;

/// Receives the tokens of one value; strings and keys are raw, with their escapes.
pub(crate) trait Sink {
    fn null(&mut self) {}
    fn bool(&mut self) {}
    fn number(&mut self, _text: &str) {}
    fn string(&mut self, _raw: &str) {}
    fn key(&mut self, _raw: &str) {}
    /// A list or dict starts at byte `at`.
    fn open(&mut self, _dict: bool, _at: usize) {}
    /// The innermost container ends with this many entries.
    fn close(&mut self, _len: usize) {}
    /// The text was cut inside the container at this depth, after this many entries.
    fn unfinished(&mut self, _depth: usize, _len: usize) {}
}

/// Checks a value without collecting anything.
pub(crate) struct Check;

impl Sink for Check {}

/// Where a scan ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    /// A whole value, up to this byte.
    Done(usize),
    /// The limit came before the value ended.
    Cut,
    /// Not JSON at this byte.
    Bad(usize),
    /// Nested too deeply at this byte.
    Deep(usize),
}

enum Expect {
    Value,
    ValueOrClose,
    Key,
    KeyOrClose,
    CommaOrClose,
}

struct Open {
    dict: bool,
    len: usize,
}

/// Scans one value that starts at `at` in `text`, reading no byte from `limit` on.
///
/// # Errors
///
/// Returns `Cancelled` when the caller stops the work.
pub(crate) fn scan(
    text: &str,
    at: usize,
    limit: usize,
    meter: &mut Meter<'_>,
    sink: &mut impl Sink,
) -> Result<End, Error> {
    let mut stack = Vec::new();
    let end = tokens(text, at, limit, meter, sink, &mut stack)?;
    if end == End::Cut {
        for (depth, open) in stack.iter().enumerate() {
            sink.unfinished(depth, open.len);
        }
    }
    Ok(end)
}

fn tokens(
    text: &str,
    mut at: usize,
    limit: usize,
    meter: &mut Meter<'_>,
    sink: &mut impl Sink,
    stack: &mut Vec<Open>,
) -> Result<End, Error> {
    let bytes = text
        .as_bytes()
        .get(..limit.min(text.len()))
        .unwrap_or_default();
    let whole = bytes.len() == text.len();
    let ended = |at: usize| if whole { End::Bad(at) } else { End::Cut };
    let mut expect = Expect::Value;
    loop {
        let from = at;
        while bytes
            .get(at)
            .is_some_and(|b| matches!(b, b' ' | b'\n' | b'\r' | b'\t'))
        {
            at += 1;
            if at - from == CHUNK {
                break;
            }
        }
        meter.charge(at - from + 1)?;
        if at - from == CHUNK {
            continue;
        }
        let Some(byte) = bytes.get(at).copied() else {
            return Ok(ended(at));
        };
        match (&expect, byte) {
            (Expect::CommaOrClose, b',') => {
                let dict = stack.last().is_some_and(|open| open.dict);
                expect = if dict { Expect::Key } else { Expect::Value };
                at += 1;
                continue;
            }
            (Expect::ValueOrClose | Expect::CommaOrClose, b']')
            | (Expect::KeyOrClose | Expect::CommaOrClose, b'}') => {
                match stack.pop() {
                    Some(open) if open.dict == (byte == b'}') => sink.close(open.len),
                    _ => return Ok(End::Bad(at)),
                }
                at += 1;
            }
            (Expect::Key | Expect::KeyOrClose, b'"') => {
                let Some(end) = string_end(bytes, at + 1, meter)? else {
                    return Ok(ended(at));
                };
                sink.key(text.get(at + 1..end).unwrap_or_default());
                at = end + 1;
                let gap = bytes.get(at..).unwrap_or_default();
                let space = gap
                    .iter()
                    .take(CHUNK)
                    .take_while(|b| b.is_ascii_whitespace())
                    .count();
                at += space;
                match bytes.get(at) {
                    Some(b':') => at += 1,
                    Some(_) => return Ok(End::Bad(at)),
                    None => return Ok(ended(at)),
                }
                expect = Expect::Value;
                continue;
            }
            (Expect::Value | Expect::ValueOrClose, _) => {
                if let Some(open) = stack.last_mut() {
                    open.len += 1;
                }
                meter.work.values_visited += 1;
                match byte {
                    b'{' | b'[' => {
                        if stack.len() == MAX_NESTING {
                            return Ok(End::Deep(at));
                        }
                        let dict = byte == b'{';
                        sink.open(dict, at);
                        stack.push(Open { dict, len: 0 });
                        expect = if dict {
                            Expect::KeyOrClose
                        } else {
                            Expect::ValueOrClose
                        };
                        at += 1;
                        continue;
                    }
                    b'"' => {
                        let Some(end) = string_end(bytes, at + 1, meter)? else {
                            return Ok(ended(at));
                        };
                        sink.string(text.get(at + 1..end).unwrap_or_default());
                        at = end + 1;
                    }
                    _ => {
                        let word = bytes.get(at..).unwrap_or_default();
                        let len = word
                            .iter()
                            .take(CHUNK)
                            .take_while(|b| b.is_ascii_alphanumeric() || b"+-.".contains(b))
                            .count();
                        meter.charge(len)?;
                        if at + len == bytes.len() && !whole {
                            return Ok(End::Cut);
                        }
                        let word = text.get(at..at + len).unwrap_or_default();
                        match word {
                            "null" => sink.null(),
                            "true" | "false" => sink.bool(),
                            _ if is_number(word.as_bytes()) => sink.number(word),
                            _ => return Ok(End::Bad(at)),
                        }
                        at += len;
                    }
                }
            }
            _ => return Ok(End::Bad(at)),
        }
        if stack.is_empty() {
            return Ok(End::Done(at));
        }
        expect = Expect::CommaOrClose;
    }
}

/// The closing quote of a string whose content starts at `from`.
fn string_end(bytes: &[u8], from: usize, meter: &mut Meter<'_>) -> Result<Option<usize>, Error> {
    let mut at = from;
    loop {
        let rest = bytes.get(at..).unwrap_or_default();
        let part = rest.get(..rest.len().min(CHUNK)).unwrap_or_default();
        if part.is_empty() {
            return Ok(None);
        }
        let found = memchr2(b'"', b'\\', part);
        let plain = part.get(..found.unwrap_or(part.len())).unwrap_or_default();
        meter.charge(plain.len() + 1)?;
        // Raw control characters are not allowed in a JSON string.
        if plain.iter().fold(false, |bad, b| bad | (*b < 0x20)) {
            return Ok(None);
        }
        at += plain.len();
        match found.and_then(|found| part.get(found)) {
            Some(b'"') => return Ok(Some(at)),
            Some(_) => at += 2,
            None => {}
        }
    }
}

/// JSON's number grammar.
fn is_number(word: &[u8]) -> bool {
    let digits = |word: &[u8]| word.iter().take_while(|b| b.is_ascii_digit()).count();
    let word = word.strip_prefix(b"-").unwrap_or(word);
    let whole = digits(word);
    if whole == 0 || whole > 1 && word.starts_with(b"0") {
        return false;
    }
    let mut rest = word.get(whole..).unwrap_or_default();
    if let Some(fraction) = rest.strip_prefix(b".") {
        let len = digits(fraction);
        if len == 0 {
            return false;
        }
        rest = fraction.get(len..).unwrap_or_default();
    }
    if let Some(exponent) = rest.strip_prefix(b"e").or_else(|| rest.strip_prefix(b"E")) {
        let exponent = exponent
            .strip_prefix(b"+")
            .or_else(|| exponent.strip_prefix(b"-"))
            .unwrap_or(exponent);
        let len = digits(exponent);
        return len > 0 && len == exponent.len();
    }
    rest.is_empty()
}
