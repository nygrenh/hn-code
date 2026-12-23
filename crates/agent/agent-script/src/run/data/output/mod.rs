//! Pages of a call's stored output, and the bodies results carry.
use crate::prelude::*;

use agent::{
    BranchReads, ByteRange, CaptureState, MAX_RANGE_BYTES, OutputCapture, OutputHandle, ResultBody,
    SubCallOutcome,
};
use frame_protocol::RaisedKind;

use super::{Answer, find, integer, options::Options, raise, refused};
use crate::value::{self, Body};

/// Largest stored body a result carries; the rest is paged with `read_output`.
const MAX_INLINE_BODY: u64 = 8 * 1024 * 1024;

/// Largest and default `limit` of a page, in bytes.
const MAX_LIMIT: u64 = 1024 * 1024;
const DEFAULT_LIMIT: u64 = 32 * 1024;

/// Reads one page of the text of the call `id` names; offsets count the stored bytes.
pub(super) async fn page(reads: &dyn BranchReads, id: &str, options: Option<Value>) -> Answer {
    let mut options = Options::new("read_output", options)?;
    let offset = options.number("offset", 0, u64::MAX)?.unwrap_or(0);
    let limit = options
        .number("limit", 1, MAX_LIMIT)?
        .unwrap_or(DEFAULT_LIMIT);
    options.finish()?;
    let handle = OutputHandle::grant(find::find(reads, id).await?.call_id);
    let (mut bytes, held) = range(reads, handle, offset, limit)
        .await
        .map_err(|error| refused(&error))?;
    let mut end = offset.saturating_add(bytes.len() as u64);
    let more = end < held.captured_bytes;
    if more {
        let cut = incomplete_tail(&bytes);
        if cut == bytes.len() {
            return Err(raise(
                RaisedKind::Value,
                "limit is smaller than the next character; use at least 4",
            ));
        }
        bytes.truncate(bytes.len() - cut);
        end -= cut as u64;
    }
    let text = String::from_utf8_lossy(&bytes);
    let lossy = matches!(text, std::borrow::Cow::Owned(_));
    Ok(super::map([
        ("call_id", Value::String(handle.call_id().to_string())),
        ("truncated", Value::Bool(held.is_truncated())),
        ("reason", reason(missing(held.state), lossy)),
        ("text", Value::String(text.into_owned())),
        ("next_offset", if more { integer(end) } else { Value::None }),
    ]))
}

/// Why some of an output was never kept; `None` when all of it was.
pub(super) const fn missing(state: CaptureState) -> Option<&'static str> {
    match state {
        CaptureState::Complete => None,
        CaptureState::Capped => Some("output_limit"),
        CaptureState::Incomplete => Some("interrupted"),
        CaptureState::Missing => Some("lost"),
    }
}

/// The `reason` field of a text.
pub(super) fn reason(missing: Option<&str>, lossy: bool) -> Value {
    missing
        .or(lossy.then_some(value::INVALID_UTF8))
        .map_or(Value::None, |reason| Value::String(reason.to_owned()))
}

/// Reads up to `limit` bytes at `offset`, and what is held of the whole output.
async fn range(
    reads: &dyn BranchReads,
    handle: OutputHandle,
    offset: u64,
    limit: u64,
) -> Result<(Vec<u8>, OutputCapture), agent::Error> {
    let mut bytes = Vec::new();
    loop {
        let have = bytes.len() as u64;
        let step = (limit - have).min(u64::from(MAX_RANGE_BYTES));
        let range = ByteRange::try_new(
            offset.saturating_add(have),
            u32::try_from(step).unwrap_or(MAX_RANGE_BYTES),
        )?;
        let read = reads.read_range(handle, range).await?;
        // A reader that returns more than asked must not grow the page.
        let took = read.bytes().len().min(range.len() as usize);
        bytes.extend_from_slice(read.bytes().get(..took).unwrap_or_default());
        let have = bytes.len() as u64;
        if took == 0 || have >= limit || offset.saturating_add(have) >= read.total() {
            return Ok((bytes, *read.capture()));
        }
    }
}

/// Loads the text a script gets of a call's result; empty when it gets none.
pub(in crate::run) async fn body(
    reads: &dyn BranchReads,
    tool: &ToolDescriptor,
    outcome: &SubCallOutcome,
) -> Result<Body, agent::Error> {
    if !crate::value::has_text(tool) {
        return Ok(Body::default());
    }
    match outcome.result().and_then(|result| result.body()) {
        None => Ok(Body::default()),
        Some(ResultBody::Text(text)) => Ok(Body {
            text: text.clone(),
            ..Body::default()
        }),
        Some(ResultBody::Blob(_)) => {
            let handle = outcome.output_ref().ok_or_else(|| {
                agent::Error::new(agent::ErrorKind::Blobs, "its output was not kept")
            })?;
            load(reads, handle).await
        }
    }
}

/// How much a result holds: its text, or its fields when it has none.
pub(in crate::run) fn body_size(result: &agent::ScriptResult) -> u64 {
    match result.body() {
        Some(ResultBody::Text(text)) => text.len() as u64,
        Some(ResultBody::Blob(blob)) => blob.size(),
        None => result.structure_bytes() as u64,
    }
}

/// Loads a stored text from its start, up to the most a result carries.
pub(in crate::run) async fn load(
    reads: &dyn BranchReads,
    handle: OutputHandle,
) -> Result<Body, agent::Error> {
    let (mut bytes, held) = range(reads, handle, 0, MAX_INLINE_BODY).await?;
    if held.state == CaptureState::Missing {
        return Err(agent::Error::new(
            agent::ErrorKind::Blobs,
            "the output of this call was lost",
        ));
    }
    let cut = (bytes.len() as u64) < held.captured_bytes;
    if cut {
        bytes.truncate(bytes.len() - incomplete_tail(&bytes));
    }
    let text = String::from_utf8_lossy(&bytes);
    Ok(Body {
        lossy: matches!(text, std::borrow::Cow::Owned(_)),
        text: text.into_owned(),
        cut,
    })
}

/// Returns how many bytes at the end start a character that is cut off.
fn incomplete_tail(bytes: &[u8]) -> usize {
    (1..=bytes.len().min(3))
        .find(|&count| {
            let tail = bytes.get(bytes.len() - count..).unwrap_or_default();
            std::str::from_utf8(tail)
                .is_err_and(|error| error.valid_up_to() == 0 && error.error_len().is_none())
        })
        .unwrap_or(0)
}
