//! Adds JSON tokens to shapes.
use crate::prelude::*;
use crate::{
    form::{TOKEN_BYTES, clip},
    json::scan::{Check, End, Sink, scan},
    shapes::{Id, MAX_DEPTH, SINK, Shapes},
};
use std::borrow::Cow;

/// Raw bytes that are decoded to show a text or key.
const DECODED_BYTES: usize = 256;

/// One open container.
pub(crate) struct Frame {
    pub(crate) node: Id,
    pub(crate) dict: bool,
    /// Where its first nested dict starts.
    pub(crate) first_dict: Option<usize>,
    serial: u64,
    hint: usize,
    len: usize,
}

/// Merges a stream of values into one shape.
pub(crate) struct Collect<'s> {
    pub(crate) shapes: &'s mut Shapes,
    pub(crate) frames: Vec<Frame>,
    next: Id,
}

impl<'s> Collect<'s> {
    pub(crate) fn new(shapes: &'s mut Shapes, into: Id) -> Self {
        Self {
            shapes,
            frames: Vec::new(),
            next: into,
        }
    }

    /// Where the next value goes; in a list every item goes to the same shape.
    fn target(&mut self) -> Id {
        match self.frames.last() {
            Some(frame) if !frame.dict => self.shapes.item(frame.node),
            _ => self.next,
        }
    }

    /// Forgets that containers still open at the end of a cut text were read.
    pub(crate) fn abandon_open(&mut self) {
        for frame in &self.frames {
            if frame.dict {
                self.shapes.abandon(frame.node, frame.serial);
                self.shapes.close_dict(frame.node, frame.len);
            } else {
                self.shapes.list(frame.node, frame.len);
            }
            self.shapes.mark_unfinished(frame.node);
        }
    }
}

impl Sink for Collect<'_> {
    fn null(&mut self) {
        let target = self.target();
        self.shapes.null(target);
    }

    fn bool(&mut self) {
        let target = self.target();
        self.shapes.bool(target);
    }

    fn number(&mut self, text: &str) {
        let target = self.target();
        add_number(self.shapes, target, text);
    }

    fn string(&mut self, raw: &str) {
        let target = self.target();
        self.shapes.sized_text(target, &decode(raw), raw.len());
    }

    fn key(&mut self, raw: &str) {
        if let Some(frame) = self.frames.last_mut() {
            let key = if raw.len() > DECODED_BYTES {
                Cow::Borrowed(raw)
            } else {
                decode(raw)
            };
            self.next = self
                .shapes
                .field(frame.node, &key, &mut frame.hint, frame.serial);
        }
    }

    fn open(&mut self, dict: bool, at: usize) {
        let target = self.target();
        if dict && let Some(parent) = self.frames.last_mut() {
            parent.first_dict.get_or_insert(at);
        }
        let node = if self.frames.len() < MAX_DEPTH {
            target
        } else {
            SINK
        };
        let serial = self.shapes.next_serial();
        self.frames.push(Frame {
            node,
            dict,
            first_dict: None,
            serial,
            hint: 0,
            len: 0,
        });
        if dict {
            // The length is only known at the end; see `close`.
            self.shapes.open_dict(node);
        }
    }

    fn unfinished(&mut self, depth: usize, len: usize) {
        if let Some(frame) = self.frames.get_mut(depth) {
            frame.len = len;
        }
    }

    fn close(&mut self, len: usize) {
        let Some(frame) = self.frames.pop() else {
            return;
        };
        if frame.dict {
            self.shapes.close_dict(frame.node, len);
        } else {
            self.shapes.list(frame.node, len);
        }
    }
}

/// Adds a number written as text; whole numbers beyond 64 bits have no range.
pub(crate) fn add_number(shapes: &mut Shapes, into: Id, text: &str) {
    if let Ok(value) = text.parse::<i64>() {
        shapes.int(into, value);
    } else if text.bytes().any(|b| matches!(b, b'.' | b'e' | b'E')) {
        shapes.float(into, text.parse().unwrap_or(f64::NAN));
    } else {
        shapes.big_int(into);
    }
}

/// Adds one row if it is a single valid JSON value, and leaves the shapes alone otherwise.
///
/// # Errors
///
/// Returns `Cancelled` when the caller stops the work.
pub(crate) fn add_record(
    shapes: &mut Shapes,
    into: Id,
    row: &str,
    meter: &mut Meter<'_>,
) -> Result<bool, Error> {
    match scan(row, 0, row.len(), meter, &mut Check)? {
        End::Done(end)
            if row
                .get(end..)
                .is_some_and(|rest| rest.trim_ascii().is_empty()) =>
        {
            scan(row, 0, row.len(), meter, &mut Collect::new(shapes, into))?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// The start of a JSON string without its escapes.
fn decode(raw: &str) -> Cow<'_, str> {
    // A little more than a token, so that the tally still sees that it is cut.
    let (start, cut) = clip(raw, DECODED_BYTES);
    if !start.contains('\\') {
        return Cow::Borrowed(start);
    }
    let mut out = String::new();
    let mut chars = start.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('b' | 'f') => out.push(' '),
            Some('u') => {
                let code: String = chars.by_ref().take(4).collect();
                let code = u32::from_str_radix(&code, 16).unwrap_or(0xfffd);
                out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    if cut && out.len() <= TOKEN_BYTES {
        out.push_str(" ...");
    }
    Cow::Owned(out)
}
