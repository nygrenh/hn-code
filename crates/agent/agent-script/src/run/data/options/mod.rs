//! The keywords of `read_output`.
use crate::prelude::*;

use agent::PageCursor;
use frame_protocol::{RaisedKind, SafeError};

use super::raise;

/// Largest and default `limit`, in bytes.
const MAX_LIMIT: u64 = 1024 * 1024;
pub(super) const DEFAULT_LIMIT: u64 = 32 * 1024;

/// What `read_output` reads.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Kind {
    /// The output of a call.
    #[default]
    Output,
    /// The calls a script made.
    Calls,
    /// The scripts of a turn.
    Scripts,
}

/// The validated keywords; absent ones are `None`.
#[derive(Debug, Default)]
pub(super) struct Options {
    pub(super) kind: Kind,
    pub(super) offset: Option<u64>,
    pub(super) limit: Option<u64>,
    pub(super) cursor: Option<PageCursor>,
}

impl Options {
    pub(super) fn parse(options: Option<Value>) -> Result<Self, SafeError> {
        let fields = match options {
            None | Some(Value::None) => Vec::new(),
            Some(Value::Map(fields)) => fields,
            Some(_) => {
                return Err(raise(
                    RaisedKind::Type,
                    "read_output takes its options as keywords",
                ));
            }
        };
        let mut parsed = Self::default();
        for (name, value) in fields {
            match name.as_str() {
                "kind" => parsed.kind = kind(&value)?,
                "offset" => {
                    let offset = number(&value).ok_or_else(|| {
                        raise(RaisedKind::Value, "offset must be a nonnegative integer")
                    })?;
                    parsed.offset = Some(offset);
                }
                "limit" => {
                    let limit = number(&value).filter(|limit| (1..=MAX_LIMIT).contains(limit));
                    parsed.limit = Some(limit.ok_or_else(|| {
                        raise(
                            RaisedKind::Value,
                            format!("limit must be an integer from 1 to {MAX_LIMIT}"),
                        )
                    })?);
                }
                "cursor" => parsed.cursor = cursor(value)?,
                _ => {
                    return Err(raise(
                        RaisedKind::Type,
                        format!(
                            "read_output has no option `{name}`; use kind, offset, limit or cursor"
                        ),
                    ));
                }
            }
        }
        match parsed.kind {
            Kind::Output if parsed.cursor.is_some() => Err(raise(
                RaisedKind::Value,
                "cursor is for kind=\"calls\" and kind=\"scripts\"; page an output with offset",
            )),
            Kind::Calls | Kind::Scripts if parsed.offset.is_some() => Err(raise(
                RaisedKind::Value,
                "offset is for outputs; pass the last page's next_cursor as cursor",
            )),
            _ => Ok(parsed),
        }
    }
}

fn kind(value: &Value) -> Result<Kind, SafeError> {
    match value {
        Value::String(kind) if kind == "output" => Ok(Kind::Output),
        Value::String(kind) if kind == "calls" => Ok(Kind::Calls),
        Value::String(kind) if kind == "scripts" => Ok(Kind::Scripts),
        _ => Err(raise(
            RaisedKind::Value,
            "kind must be \"output\", \"calls\" or \"scripts\"",
        )),
    }
}

fn number(value: &Value) -> Option<u64> {
    match value {
        Value::Integer(number) => u64::try_from(*number).ok(),
        _ => None,
    }
}

fn cursor(value: Value) -> Result<Option<PageCursor>, SafeError> {
    let invalid = || {
        raise(
            RaisedKind::Value,
            "cursor must be the next_cursor of the page before",
        )
    };
    match value {
        Value::None => Ok(None),
        Value::String(cursor) => PageCursor::try_new(cursor)
            .map(Some)
            .map_err(|_error| invalid()),
        _ => Err(invalid()),
    }
}
