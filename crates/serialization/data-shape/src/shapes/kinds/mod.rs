//! Writes the types and texts one shape has seen.
use crate::prelude::*;
use crate::{
    form::{Level, class_name},
    output::{Style, quote},
    shapes::shape::{Range, Shape},
    tally::{Kind, Tally},
};

/// Text this long is worth its own length note.
const LONG_TEXT: usize = 200;

fn range<T: PartialEq + std::fmt::Display>(range: &Range<T>, count: u64, mode: Mode) -> String {
    match (range.low == range.high, mode) {
        // A single number is the value itself, not a range.
        (_, Mode::Structure) if count < 3 || range.low == range.high => String::new(),
        (true, _) => format!(" {}", range.low),
        (false, _) => format!(" {}..{}", range.low, range.high),
    }
}

fn float_range(shape: &Shape, mode: Mode) -> String {
    let Range { low, high } = shape.float_range;
    let short = |v: f64| {
        let size = v.abs();
        if size >= 1e15 || size < 1e-4 && size > 0.0 {
            format!("{v:e}")
        } else {
            format!("{v}")
        }
    };
    range(
        &Range {
            low: short(low),
            high: short(high),
        },
        shape.floats,
        mode,
    )
}

/// The types seen, with counts when there is more than one.
pub(super) fn kinds(shape: &Shape, missing: u64, style: Style) -> String {
    let mut parts: Vec<(u64, String)> = vec![
        (
            shape.ints,
            format!("int{}", range(&shape.int_range, shape.ints, style.mode)),
        ),
        (shape.big_ints, "int beyond 64 bits".to_owned()),
        (
            shape.floats,
            format!("float{}", float_range(shape, style.mode)),
        ),
        (shape.nans, "nan".to_owned()),
        (shape.strings, strings(shape, style)),
        (shape.bools, "bool".to_owned()),
        (shape.lists, format!("list of {}", lengths(shape))),
        (shape.dicts, style.dict.to_owned()),
    ];
    parts.extend(
        shape
            .others
            .iter()
            .map(|(name, count)| (*count, (*name).to_owned())),
    );
    parts.push((shape.nulls, style.null.to_owned()));
    parts.push((missing, "MISSING".to_owned()));
    parts.retain(|part| part.0 > 0);
    if let [only] = parts.as_slice() {
        return only.1.clone();
    }
    let counted: Vec<String> = parts
        .iter()
        .map(|(n, text)| style.count(*n, text))
        .collect();
    if counted.is_empty() {
        "nothing read".to_owned()
    } else {
        counted.join(" | ")
    }
}

fn lengths(shape: &Shape) -> String {
    let len = &shape.list_len;
    let more = if shape.unfinished { "+" } else { "" };
    if len.low == len.high {
        format!("{}{more}", len.high)
    } else {
        format!("{}..{}{more}", len.low, len.high)
    }
}

fn strings(shape: &Shape, style: Style) -> String {
    let mut out = "str".to_owned();
    if shape.strings == 0 {
        return out;
    }
    if shape.longest > LONG_TEXT {
        out.push_str(&format!(" up to {} bytes", shape.longest));
    }
    if style.mode == Mode::Structure {
        out.push_str(&classes(&shape.tally, style));
        return out;
    }
    let view = shape.tally.view();
    let sorted = view.sorted();
    let shown = |level: Level, kind: &Kind| match level {
        Level::Raw => quote(&kind.text),
        Level::Class => class_name(&kind.text).to_owned(),
        _ => format!("like {}", quote(&kind.text)),
    };
    if let [only] = sorted.as_slice() {
        let example = only.example.as_ref().map(|e| format!(" e.g. {}", quote(e)));
        let text = if view.level <= Level::Mask {
            shown(view.level, only)
        } else {
            String::new()
        };
        let gap = if text.is_empty() { "" } else { " " };
        let example = if text.is_empty() {
            example.unwrap_or_default()
        } else {
            String::new()
        };
        out.push_str(&format!("{gap}{text}{example}"));
        return out;
    }
    if view.level == Level::Raw && sorted.iter().all(|kind| kind.count == 1) {
        let texts: Vec<String> = sorted.iter().map(|kind| quote(&kind.text)).collect();
        out.push_str(&format!(" {}", texts.join("/")));
        return out;
    }
    let last = sorted.len().saturating_sub(1);
    let parts: Vec<String> = sorted
        .iter()
        .enumerate()
        .map(|(at, kind)| {
            let mut text = style.count(kind.count, &shown(view.level, kind));
            // Merged forms need one real value; the rarest matters as much as the most common.
            if view.level > Level::Mask
                && (at == 0 || at == last)
                && let Some(example) = &kind.example
            {
                text.push_str(&format!(" e.g. {}", quote(example)));
            }
            text
        })
        .collect();
    out.push_str(&format!(" ({})", parts.join(", ")));
    out
}

/// Kinds of text by name only, which never shows the text itself.
fn classes(tally: &Tally, style: Style) -> String {
    let mut view = tally.clone();
    while view.level < Level::Class {
        view.promote();
    }
    match view.sorted().as_slice() {
        [] => String::new(),
        [only] if class_name(&only.text) == "text" => String::new(),
        [only] => format!(" ({})", class_name(&only.text)),
        many => {
            let parts: Vec<String> = many
                .iter()
                .map(|k| style.count(k.count, class_name(&k.text)))
                .collect();
            format!(" ({})", parts.join(", "))
        }
    }
}
