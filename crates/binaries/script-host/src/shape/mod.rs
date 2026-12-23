//! `shape`: describes a value of the script without sending it to the master.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::atomic::Ordering;

use data_shape::{Mode, Node, ValueRef, describe_value};
use monty::FunctionCall;
use monty_types::{
    ExcType, LIVE_MEMORY, MontyException, MontyObject, ObjectRef,
    unstable::{self, MontyNode},
};

pub(crate) use guard::{HOST, lead};

mod guard;

/// Memory left free while a copy exists, for describing it and for errors in the size estimate.
const RESERVE: usize = 56 * 1024 * 1024;

/// Memory left free for the interpreter while the size of a value is added up.
const SCRIPT_RESERVE: usize = 2 * 1024 * 1024;

/// Memory limits in bytes.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    /// What ends the helper when it is passed.
    pub(crate) process: usize,
    /// What the interpreter allows the script.
    pub(crate) script: usize,
}

/// Answers one call of [`HOST`] and frees its arguments; `None` when `cancelled` ended the work.
pub(crate) fn answer(
    call: &mut FunctionCall,
    limits: Limits,
    cancelled: &mut dyn FnMut() -> bool,
) -> Option<Result<MontyObject, MontyException>> {
    let args = std::mem::take(&mut call.args);
    let Some(value) = args.arg(0) else {
        let live = LIVE_MEMORY.load(Ordering::Relaxed);
        let left = |limit: usize, reserve: usize| {
            let left = limit.saturating_sub(live.saturating_add(reserve));
            MontyObject::int(i64::try_from(left).unwrap_or(i64::MAX))
        };
        return Some(Ok(MontyObject::tuple([
            left(limits.process, RESERVE),
            left(limits.script, SCRIPT_RESERVE),
        ])));
    };
    describe(value, cancelled)
}

/// Describes `value`; `None` when `cancelled` ended the work.
fn describe(
    value: ObjectRef<'_>,
    cancelled: &mut dyn FnMut() -> bool,
) -> Option<Result<MontyObject, MontyException>> {
    if let MontyNode::Repr(_) = unstable::node(value) {
        return Some(Err(MontyException::new(
            ExcType::TypeError,
            Some("shape() cannot look into this value; check whether await is missing".to_owned()),
        )));
    }
    let shape = describe_value(Seen(value), Mode::Full, cancelled).ok()?;
    Some(Ok(MontyObject::string(shape.as_str().trim_end())))
}

/// A value of the script as the describer reads it.
#[derive(Clone, Copy)]
struct Seen<'v>(ObjectRef<'v>);

impl<'v> ValueRef<'v> for Seen<'v> {
    fn node(self) -> Node<'v> {
        match unstable::node(self.0) {
            MontyNode::None => Node::Null,
            MontyNode::Bool(_) => Node::Bool,
            MontyNode::Int(value) => Node::Int(*value),
            MontyNode::BigInt(_) => Node::BigInt,
            MontyNode::Float(value) => Node::Float(*value),
            MontyNode::String(text) => Node::Str(text),
            MontyNode::List(ids)
            | MontyNode::Tuple(ids)
            | MontyNode::Set(ids)
            | MontyNode::FrozenSet(ids)
            | MontyNode::NamedTuple { values: ids, .. } => Node::List(ids.len()),
            MontyNode::Dict(pairs) => Node::Dict(pairs.len()),
            MontyNode::Bytes(_) => Node::Other("bytes"),
            MontyNode::Date(_) => Node::Other("date"),
            MontyNode::DateTime(_) => Node::Other("datetime"),
            MontyNode::TimeDelta(_) => Node::Other("timedelta"),
            MontyNode::Decimal(_) => Node::Other("Decimal"),
            MontyNode::Path(_) => Node::Other("Path"),
            MontyNode::Cycle(_) => Node::Other("a container that holds this one"),
            _ => Node::Other("object"),
        }
    }

    fn item(self, index: usize) -> Option<Self> {
        let (MontyNode::List(ids)
        | MontyNode::Tuple(ids)
        | MontyNode::Set(ids)
        | MontyNode::FrozenSet(ids)
        | MontyNode::NamedTuple { values: ids, .. }) = unstable::node(self.0)
        else {
            return None;
        };
        Some(self.child(*ids.get(index)?))
    }

    fn entry(self, index: usize) -> Option<(Self, Self)> {
        let MontyNode::Dict(pairs) = unstable::node(self.0) else {
            return None;
        };
        let (key, value) = pairs.get(index)?;
        Some((self.child(*key), self.child(*value)))
    }
}

impl Seen<'_> {
    fn child(self, id: unstable::NodeId) -> Self {
        Self(unstable::child(self.0, id))
    }
}

#[cfg(test)]
mod tests;
