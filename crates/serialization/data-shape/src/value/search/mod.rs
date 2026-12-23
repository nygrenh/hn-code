//! Looks through the unread entries of one large container for unusual ones.
use crate::prelude::*;
use crate::{
    form::{TOKEN_BYTES, clip},
    shapes::{Id, Shapes},
    signature::{Detail, Novelty, signature},
    value::{order::Order, walk::read_into},
};

/// Entries of a record that count for its form.
const FORM_ENTRIES: usize = 32;
/// Cost of an unusual entry when read in detail, in values.
const FOUND_VALUES: u64 = 1024;

/// A container of which only some entries were read.
pub(crate) struct Partial<V> {
    pub(crate) value: V,
    pub(crate) node: Id,
    pub(crate) dict: bool,
    pub(crate) depth: usize,
    pub(crate) order: Order,
}

impl<V> Partial<V> {
    fn child<'v>(&self, at: usize) -> Option<(Option<V>, V)>
    where
        V: ValueRef<'v>,
    {
        if self.dict {
            self.value.entry(at).map(|(key, value)| (Some(key), value))
        } else {
            self.value.item(at).map(|value| (None, value))
        }
    }

    /// Reads unusual entries in detail; returns whether every entry was checked.
    ///
    /// # Errors
    ///
    /// Returns `Cancelled` when the caller stops the work.
    pub(crate) fn search<'v>(
        &self,
        shapes: &mut Shapes,
        meter: &mut Meter<'_>,
    ) -> Result<bool, Error>
    where
        V: ValueRef<'v>,
    {
        let mut novelty = Novelty::new();
        let mut visits = meter.limits.search_values;
        let read = self.order.read();
        for (turn, at) in self.order.taken().enumerate() {
            let Some((_, value)) = self.child(at) else {
                continue;
            };
            let mut seen = 0;
            novelty.learn(turn >= read / 2, |detail| {
                let (form, visited) = form(value, detail, 0);
                seen = visited;
                form
            });
            meter.charge(seen as usize * 8)?;
            visits = visits.saturating_sub(seen);
            // Half the visits are kept for the entries that were not read.
            if visits < meter.limits.search_values / 2 {
                return Ok(false);
            }
        }
        let Some(detail) = novelty.choose() else {
            return Ok(false);
        };
        let mut found = 0;
        for at in self.order.rest() {
            let Some((key, value)) = self.child(at) else {
                continue;
            };
            let (form, seen) = form(value, detail, 0);
            meter.work.values_visited += seen;
            meter.charge(usize::try_from(seen).unwrap_or(usize::MAX) * 8)?;
            if visits < seen || found == meter.limits.found_rows {
                return Ok(false);
            }
            visits -= seen;
            if novelty.is_unusual(form) {
                found += 1;
                let key = key.map(ValueRef::node);
                let node = shapes.child(self.node, key);
                read_into(
                    shapes,
                    node,
                    value,
                    self.depth + 1,
                    Some(FOUND_VALUES),
                    meter,
                )?;
            }
        }
        Ok(true)
    }
}

impl Shapes {
    /// The shape for a list item, or for a dict entry with this key.
    pub(crate) fn child(&mut self, node: Id, key: Option<Node<'_>>) -> Id {
        let serial = self.next_serial();
        match key {
            None => self.item(node),
            Some(key) => self.field(node, key_text(key), &mut 0, serial),
        }
    }
}

pub(crate) fn key_text(key: Node<'_>) -> &str {
    match key {
        Node::Str(key) => key,
        Node::Int(_) | Node::BigInt => "<int key>",
        _ => "<other key>",
    }
}

/// A signature of a value's types and texts, and how many values it looked at.
///
/// Dict entries add up without order. Nested containers count two levels deep.
fn form<'v, V: ValueRef<'v>>(value: V, detail: Detail, depth: u64) -> (u64, u64) {
    let kind = |kind: u64| (kind.wrapping_mul(0x9e37_79b9_7f4a_7c15), 1);
    match value.node() {
        Node::Null => kind(1),
        Node::Bool => kind(2),
        Node::Int(_) | Node::BigInt => kind(3),
        Node::Float(_) => kind(4),
        Node::Str(_) if detail == Detail::Coarse => kind(5),
        Node::Str(text) => {
            let (start, cut) = clip(text, TOKEN_BYTES);
            (
                signature(detail, start.as_bytes()).wrapping_add(6 + u64::from(cut)),
                1,
            )
        }
        Node::List(_) => kind(8),
        Node::Dict(len) if depth < 2 => {
            let (mut sum, mut seen) = kind(9 + len.min(FORM_ENTRIES) as u64);
            for at in 0..len.min(FORM_ENTRIES) {
                let Some((key, value)) = value.entry(at) else {
                    continue;
                };
                let (inner, visited) = form(value, detail, depth + 1);
                seen += visited;
                let name = signature(
                    Detail::Fine,
                    clip(key_text(key.node()), TOKEN_BYTES).0.as_bytes(),
                );
                let mixed = (inner ^ name.rotate_left(17)).wrapping_mul(0xd6e8_feb8_6659_fd93);
                sum = sum.wrapping_add(mixed ^ (mixed >> 32));
            }
            (sum, seen)
        }
        Node::Dict(_) => kind(7),
        Node::Other(name) => kind(100 + name.len() as u64),
    }
}
