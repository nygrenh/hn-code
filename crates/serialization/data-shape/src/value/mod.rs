//! Structured values, borrowed through a small trait so that nothing is copied.
use crate::prelude::*;
use crate::{
    output::{Style, quote},
    text,
};

mod items;
pub(crate) mod order;
mod search;
mod size;
mod walk;

/// Texts longer than this that are the point of a result are described on their own.
const LONG_TEXT: usize = 200;
/// Entries of the outer dict that are looked at for such texts.
const MAX_ENTRIES: usize = 60;
/// Such texts described for one value.
const MAX_LONG_TEXTS: usize = 3;

/// One value as seen by [`describe_value`]; containers give only their length.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Node<'v> {
    /// Python's `None` or JSON's `null`.
    Null,
    /// Either truth value.
    Bool,
    /// A whole number within 64 bits.
    Int(i64),
    /// A whole number beyond 64 bits.
    BigInt,
    /// Any float, including infinities and NaN.
    Float(f64),
    /// Text.
    Str(&'v str),
    /// A list or tuple with this many items.
    List(usize),
    /// A dict with this many entries.
    Dict(usize),
    /// Anything else by its type name, which is shown as is and must not come from data.
    Other(&'static str),
}

/// A cheap handle to a value inside a tree, graph or arena.
///
/// Open for implementation and used through generics only. `item` and `entry` must be fast for
/// any index, as large containers are read at spread-out places. The walk limits its own depth
/// and visits, so values may contain themselves.
pub trait ValueRef<'v>: Copy {
    /// The kind of this value.
    fn node(self) -> Node<'v>;
    /// The list item at `index`, below the length `node` gave.
    fn item(self, index: usize) -> Option<Self>;
    /// The dict entry at `index`, in a stable order, as key and value.
    fn entry(self, index: usize) -> Option<(Self, Self)>;
}

/// Describes a value in at most `limit` bytes; returns whether it was sampled.
///
/// # Errors
///
/// Returns `Cancelled` when the caller stops the work.
pub(crate) fn describe<'v, V: ValueRef<'v>>(
    value: V,
    mode: Mode,
    limit: usize,
    meter: &mut Meter<'_>,
) -> Result<(String, bool), Error> {
    if let Node::Str(text) = value.node() {
        return text::describe(text, mode, limit, meter);
    }
    let size = size::Size::of(value, meter)?;
    if let Node::List(len) = value.node()
        && items::are_texts(value, len)
    {
        return items::describe(value, len, size, mode, limit, meter);
    }
    let long = long_texts(value);
    let mut walked = walk::read(value, size, meter)?;
    walked.shapes.find_maps(mode);
    meter.work.entries_held += walked.shapes.len() as u64;
    let mut sampled = walked.note.is_some();
    let mut out = walked.note.unwrap_or_default();
    let style = Style {
        mode,
        sampled,
        null: "None",
        dict: "dict",
    };
    let room = limit.saturating_sub(out.len());
    let room = if long.is_empty() { room } else { room / 2 };
    out.push_str(&walked.shapes.render("value", style, room));
    let shown = long.len().min(MAX_LONG_TEXTS);
    share(meter, shown);
    for (at, (key, text)) in long.iter().take(shown).enumerate() {
        let key = if mode == Mode::Full || crate::shapes::map::is_name(key, true) {
            quote(crate::form::clip(key, 60).0)
        } else {
            "a key that looks like data".to_owned()
        };
        out.push_str(&format!("[{key}] is "));
        let room = limit.saturating_sub(out.len()) / (shown - at);
        let (text, part) = text::describe(text, mode, room, meter)?;
        sampled |= part;
        out.push_str(&text);
    }
    if long.len() > shown {
        out.push_str(&format!(
            "NOT SHOWN: {} more long texts\n",
            long.len() - shown
        ));
    }
    Ok((out, sampled))
}

/// Splits the text budgets between several texts, so that many cost no more than one.
fn share(meter: &mut Meter<'_>, texts: usize) {
    let texts = texts.max(1) as u64;
    let limits = &mut meter.limits;
    for limit in [
        &mut limits.count_bytes,
        &mut limits.text_units,
        &mut limits.json_bytes,
        &mut limits.search_units,
        &mut limits.found_rows,
        &mut limits.found_bytes,
    ] {
        *limit /= texts;
    }
}

/// Long texts directly in the outer dict: usually command output that a script has to parse.
fn long_texts<'v, V: ValueRef<'v>>(value: V) -> Vec<(&'v str, &'v str)> {
    let Node::Dict(len) = value.node() else {
        return Vec::new();
    };
    let entries = (0..len.min(MAX_ENTRIES)).filter_map(|at| value.entry(at));
    entries
        .filter_map(|(key, value)| match (key.node(), value.node()) {
            (Node::Str(key), Node::Str(text)) if text.len() > LONG_TEXT => {
                let (start, _) = crate::form::clip(text, 4096);
                let parsed = start.contains('\n') || start.starts_with(['{', '[']);
                parsed.then_some((key, text))
            }
            _ => None,
        })
        .collect()
}
