//! Inline markup: `code` and **bold** runs. Pure.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

/// How a run is styled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mark {
    Plain,
    Bold,
    Code,
}

/// Splits `s` into styled runs; markers are dropped and code wins over bold.
pub(crate) fn runs(s: &str) -> Vec<(Mark, &str)> {
    let (mut out, mut bold, mut code, mut start) = (Vec::new(), false, false, 0);
    let mark = |bold: bool, code: bool| match (code, bold) {
        (true, _) => Mark::Code,
        (false, true) => Mark::Bold,
        (false, false) => Mark::Plain,
    };
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let skip = if c == '`' {
            1
        } else if !code && c == '*' && chars.peek().is_some_and(|(_, n)| *n == '*') {
            chars.next();
            2
        } else {
            continue;
        };
        if let Some(run) = s.get(start..i).filter(|r| !r.is_empty()) {
            out.push((mark(bold, code), run));
        }
        if skip == 1 {
            code = !code;
        } else {
            bold = !bold;
        }
        start = i + skip;
    }
    if let Some(run) = s.get(start..).filter(|r| !r.is_empty()) {
        out.push((mark(bold, code), run));
    }
    out
}
