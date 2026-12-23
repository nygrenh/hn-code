//! Lists of texts, described like lines.
use crate::prelude::*;
use crate::{
    budget::CHUNK,
    output::{Style, percent},
    patterns::LINE_BYTES,
    shapes::{ROOT, Shapes},
    signature::{Novelty, signature},
    text::TextItems,
    value::{order::Order, size::Size, walk::add_leaf},
};

/// Items looked at to decide what a list holds.
const PROBES: usize = 64;

/// Whether nearly all of a spread of items are texts.
pub(crate) fn are_texts<'v, V: ValueRef<'v>>(value: V, len: usize) -> bool {
    let probes = PROBES.min(len);
    let texts = (0..probes)
        .filter_map(|at| value.item(at * len / probes.max(1)))
        .filter(|item| matches!(item.node(), Node::Str(_)))
        .count();
    texts > 0 && texts * 10 >= probes * 9
}

/// Bytes and nodes one item costs when read in detail.
fn cost(node: Node<'_>) -> u64 {
    match node {
        Node::Str(text) => text.len().min(LINE_BYTES) as u64 + crate::budget::ROW_COST,
        _ => crate::budget::ROW_COST,
    }
}

/// Describes a list whose items are texts, and counts the few that are not.
///
/// # Errors
///
/// Returns `Cancelled` when the caller stops the work.
pub(crate) fn describe<'v, V: ValueRef<'v>>(
    value: V,
    len: usize,
    size: Size,
    mode: Mode,
    limit: usize,
    meter: &mut Meter<'_>,
) -> Result<(String, bool), Error> {
    let budget = meter.limits.text_units;
    let whole = size.complete && size.text_cost <= budget;
    let mut order = if whole {
        Order::all(len)
    } else {
        Order::spread(len)
    };
    let (mut texts, mut others) = (TextItems::new(), Shapes::new());
    let (mut novelty, mut spent) = (Novelty::new(), 0);
    let mut add = |at: usize, node: Node<'v>, meter: &mut Meter<'_>| {
        meter.work.values_visited += 1;
        match node {
            Node::Str(text) => texts.add(at, text, meter),
            node => {
                add_leaf(&mut others, ROOT, node);
                meter.charge(1)
            }
        }
    };
    while spent < budget
        && let Some(at) = order.next()
    {
        let Some(node) = value.item(at).map(V::node) else {
            continue;
        };
        spent += cost(node);
        add(at, node, meter)?;
        if !whole {
            let late = spent > budget / 2;
            novelty.learn(late, |detail| form(detail, node));
        }
    }
    let mut searched = None;
    let sampled = !order.is_done();
    if sampled && let Some(detail) = novelty.choose() {
        let (mut seen, mut found) = (0, 0);
        let mut units = meter.limits.search_units;
        for at in order.rest() {
            let Some(node) = value.item(at).map(V::node) else {
                continue;
            };
            let units_needed = cost(node).min(CHUNK as u64);
            if found == meter.limits.found_rows || units < units_needed {
                break;
            }
            units -= units_needed;
            seen += 1;
            meter.charge(usize::try_from(units_needed).unwrap_or_default())?;
            meter.work.bytes_scanned += units_needed;
            if novelty.is_unusual(form(detail, node)) {
                found += 1;
                add(at, node, meter)?;
            }
        }
        searched = Some((seen, order.left()));
    }
    let read = order.read() as u64;
    let style = Style {
        mode,
        sampled,
        null: "None",
        dict: "dict",
    };
    let mut out = format!("list of {len} str; # is a number, * is text\n");
    if sampled {
        let rare = match searched {
            Some((seen, all)) if seen == all => {
                "all other items were checked for unusual form, but rare words may be missing"
            }
            _ => "rare values may be missing",
        };
        out.push_str(&format!(
            "sampled: {read} of {len} items ({}); {rare}; N+ means at least N\n",
            percent(read, len as u64)
        ));
    }
    let odd = others.get(ROOT).is_some_and(|s| s.count > 0);
    if odd {
        out.push_str(&others.render("items that are not text", style, limit / 4));
    }
    out.push_str(&texts.render(style, limit.saturating_sub(out.len()), meter));
    Ok((out, sampled))
}

fn form(detail: crate::signature::Detail, node: Node<'_>) -> u64 {
    match node {
        Node::Str(text) => signature(
            detail,
            text.as_bytes()
                .get(..text.len().min(LINE_BYTES))
                .unwrap_or_default(),
        ),
        Node::Null => 1,
        Node::Bool => 2,
        Node::Int(_) | Node::BigInt => 3,
        Node::Float(_) => 4,
        _ => 5,
    }
}
