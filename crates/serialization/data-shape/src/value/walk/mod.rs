//! Reads structured values into shapes with an explicit stack and a budget of visits.
use crate::prelude::*;
use crate::{
    form::TOKEN_BYTES,
    output::percent,
    shapes::{Id, MAX_DEPTH, MAX_FIELDS, ROOT, SINK, Shapes},
    value::{
        order::Order,
        search::{Partial, key_text},
        size::Size,
    },
};

/// Children that share a budget before later ones get less, so one cannot use it all.
const FAIR_SHARE: u64 = 16;
/// Work units per value on top of its text.
pub(super) const VALUE_COST: usize = 8;

/// The merged shape of a value and, if sampled, one line that says so.
pub(crate) struct Walked {
    pub(crate) shapes: Shapes,
    pub(crate) note: Option<String>,
}

/// Reads all of a value if it fits the budget, else an even sample of its containers.
///
/// # Errors
///
/// Returns `Cancelled` when the caller stops the work.
pub(crate) fn read<'v, V: ValueRef<'v>>(
    value: V,
    size: Size,
    meter: &mut Meter<'_>,
) -> Result<Walked, Error> {
    let mut shapes = Shapes::new();
    let whole = size.complete && size.values <= meter.limits.values;
    let budget = (!whole).then_some(meter.limits.values);
    let (read, partial) = read_into(&mut shapes, ROOT, value, 0, budget, meter)?;
    let Some(partial) = partial else {
        return Ok(Walked { shapes, note: None });
    };
    let rare = if partial.search(&mut shapes, meter)? {
        "entries left out of the largest container were checked for unusual form"
    } else {
        "rare values may be missing"
    };
    let all = if size.complete {
        format!("{} values ({})", size.values, percent(read, size.values))
    } else {
        format!("more than {} values", size.values)
    };
    let note = format!("sampled: {read} of {all}; {rare}; N+ means at least N\n");
    Ok(Walked {
        shapes,
        note: Some(note),
    })
}

struct Frame<V> {
    value: V,
    node: Id,
    dict: bool,
    order: Order,
    /// Few entries that are all read, as missing fields depend on it.
    record: bool,
    given: u64,
    left: u64,
    hint: usize,
    serial: u64,
}

/// Adds a value to `into`; returns values read and the outermost container read in part.
///
/// # Errors
///
/// Returns `Cancelled` when the caller stops the work.
pub(crate) fn read_into<'v, V: ValueRef<'v>>(
    shapes: &mut Shapes,
    into: Id,
    value: V,
    depth: usize,
    budget: Option<u64>,
    meter: &mut Meter<'_>,
) -> Result<(u64, Option<Partial<V>>), Error> {
    let mut frames: Vec<Frame<V>> = Vec::new();
    let mut partial: Option<Partial<V>> = None;
    let mut read = 0;
    let mut next = Some((value, into, budget.unwrap_or(u64::MAX)));
    loop {
        if let Some((value, node, given)) = next.take() {
            read += 1;
            meter.work.values_visited += 1;
            let kind = value.node();
            let text = if let Node::Str(text) = kind {
                text.len().min(TOKEN_BYTES)
            } else {
                0
            };
            meter.charge(VALUE_COST + text)?;
            let (len, dict) = match kind {
                Node::List(len) => (len, false),
                Node::Dict(len) => (len, true),
                leaf => {
                    add_leaf(shapes, node, leaf);
                    continue;
                }
            };
            let record = dict && len <= MAX_FIELDS;
            let needed = if record { len as u64 } else { 1 };
            let enter = depth + frames.len() < MAX_DEPTH && given > needed && node != SINK;
            if dict {
                shapes.dict(node, len, enter);
            } else {
                shapes.list(node, len);
            }
            if enter {
                let whole = budget.is_none() || record;
                frames.push(Frame {
                    value,
                    node,
                    dict,
                    order: if whole {
                        Order::all(len)
                    } else {
                        Order::spread(len)
                    },
                    record,
                    given,
                    left: given - 1,
                    hint: 0,
                    serial: shapes.next_serial(),
                });
                continue;
            }
            // Its entries stay unread, but it was still visited.
            if let Some(parent) = frames.last_mut() {
                parent.left = parent.left.saturating_sub(1);
            }
            if len > 0 && partial.as_ref().is_none_or(|p| p.depth > frames.len()) {
                let order = Order::spread(len);
                partial = Some(Partial {
                    value,
                    node,
                    dict,
                    depth: frames.len(),
                    order,
                });
            }
        }
        let Some(frame) = frames.last_mut() else {
            return Ok((read, partial));
        };
        let at = if frame.left > 0 || frame.record {
            frame.order.next()
        } else {
            None
        };
        let Some(at) = at else {
            let Some(frame) = frames.pop() else {
                return Ok((read, partial));
            };
            if let Some(parent) = frames.last_mut() {
                parent.left = parent.left.saturating_sub(frame.given - frame.left);
            }
            let outer = partial.as_ref().is_none_or(|p| p.depth > frames.len());
            if !frame.order.is_done() && outer {
                partial = Some(Partial {
                    value: frame.value,
                    node: frame.node,
                    dict: frame.dict,
                    depth: frames.len(),
                    order: frame.order,
                });
            }
            continue;
        };
        let left = frame.order.left() as u64 + 1;
        let given = (frame.left / left.min(FAIR_SHARE)).max(1).min(frame.left);
        let child = if frame.dict {
            frame.value.entry(at).map(|(key, value)| {
                let key = key.node();
                (
                    value,
                    shapes.field(frame.node, key_text(key), &mut frame.hint, frame.serial),
                )
            })
        } else {
            frame
                .value
                .item(at)
                .map(|value| (value, shapes.item(frame.node)))
        };
        if let Some((value, node)) = child {
            // A leaf costs one; containers return what they do not use.
            if !matches!(value.node(), Node::List(_) | Node::Dict(_)) {
                frame.left = frame.left.saturating_sub(1);
            }
            next = Some((value, node, given));
        }
    }
}

pub(crate) fn add_leaf(shapes: &mut Shapes, into: Id, node: Node<'_>) {
    match node {
        Node::Null => shapes.null(into),
        Node::Bool => shapes.bool(into),
        Node::Int(value) => shapes.int(into, value),
        Node::BigInt => shapes.big_int(into),
        Node::Float(value) => shapes.float(into, value),
        Node::Str(text) => shapes.text(into, text),
        Node::Other(name) => shapes.other(into, name),
        Node::List(len) => shapes.list(into, len),
        Node::Dict(len) => shapes.dict(into, len, false),
    }
}
