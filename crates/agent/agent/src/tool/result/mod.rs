//! The typed result a script receives from a tool call.
use crate::prelude::*;

use id_base::ToolCallId;
use std::{collections::BTreeMap, fmt};

pub use value::{FieldValue, MAX_RESULT_FIELD_TEXT_BYTES, MAX_RESULT_LIST_ITEMS, Records};

mod value;

/// Largest number of fields of one [`ScriptResult`].
pub const MAX_RESULT_FIELDS: usize = 32;

/// Largest field name, in bytes.
pub const MAX_RESULT_FIELD_NAME_BYTES: usize = 64;

/// Most bytes of all fields together; see [`FieldValue::bytes`].
pub const MAX_RESULT_STRUCTURE_BYTES: usize = 512 * 1024;

/// Largest [`ScriptResult::reason`], in bytes.
pub const MAX_RESULT_REASON_BYTES: usize = 40;

/// Largest inline text body, in bytes; larger bodies are stored as blobs.
pub const MAX_RESULT_INLINE_BYTES: usize = 256 * 1024;

/// Whether the tool omitted data the caller asked for.
///
/// Distinct from model preview truncation and from storing a body as a blob.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Truncation {
    /// Everything requested was returned.
    Complete,
    /// The tool omitted requested data.
    Truncated,
}

/// What a process wrote, apart from the text made of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RawOutput {
    total_bytes: u64,
    lossy: bool,
}

impl RawOutput {
    /// Describes output of `total_bytes`; `lossy` says its inline text replaced invalid UTF-8.
    pub const fn new(total_bytes: u64, lossy: bool) -> Self {
        Self { total_bytes, lossy }
    }

    /// Returns the bytes written, also those that were not kept.
    pub const fn total_bytes(self) -> u64 {
        self.total_bytes
    }

    /// Returns whether an inline body differs from the bytes written.
    pub const fn is_lossy(self) -> bool {
        self.lossy
    }
}

/// The text body of a result.
#[derive(Clone, Eq, PartialEq)]
pub enum ResultBody {
    /// Text held inline, at most [`MAX_RESULT_INLINE_BYTES`].
    Text(String),
    /// Text stored as a blob, read back by range.
    Blob(BlobRef),
}

impl fmt::Debug for ResultBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(text) => formatter
                .debug_struct("Text")
                .field("bytes", &text.len())
                .finish(),
            Self::Blob(blob) => formatter.debug_tuple("Blob").field(blob).finish(),
        }
    }
}

/// The owned data a tool hands to a script, apart from the durable summary and preview.
///
/// Tools build it from what they computed, never by parsing the summary.
#[derive(Clone, Eq, PartialEq)]
pub struct ScriptResult {
    fields: BTreeMap<String, FieldValue>,
    body: Option<ResultBody>,
    truncation: Truncation,
    fields_cut: bool,
    reason: Option<String>,
    raw: Option<RawOutput>,
}

impl ScriptResult {
    /// Creates a result with no fields and no body; `truncation` is that of its body.
    pub const fn new(truncation: Truncation) -> Self {
        Self {
            fields: BTreeMap::new(),
            body: None,
            truncation,
            fields_cut: false,
            reason: None,
            raw: None,
        }
    }

    /// Marks the result as truncated although its body is whole.
    #[must_use]
    pub const fn with_cut_fields(mut self) -> Self {
        self.fields_cut = true;
        self
    }

    /// Says why the result is truncated, or what else is wrong with it.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for an empty reason, one over
    /// [`MAX_RESULT_REASON_BYTES`] or one with control characters. `self` is consumed.
    pub fn with_reason(mut self, reason: impl Into<String>) -> Result<Self, Error> {
        let reason = reason.into();
        if !crate::text::is_label(&reason, MAX_RESULT_REASON_BYTES) {
            return Err(agent_err!(InvalidRequest, "result reason is invalid"));
        }
        self.reason = Some(reason);
        Ok(self)
    }

    /// Adds what is known of the process output behind the body.
    #[must_use]
    pub const fn with_raw_output(mut self, raw: RawOutput) -> Self {
        self.raw = Some(raw);
        self
    }

    /// Adds or replaces a field.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for an empty or long name, a value over its
    /// bounds, more than [`MAX_RESULT_FIELDS`] fields, or more than
    /// [`MAX_RESULT_STRUCTURE_BYTES`] in all of them. Nothing is cut. `self` is consumed.
    pub fn with_field(mut self, name: impl Into<String>, value: FieldValue) -> Result<Self, Error> {
        let name = name.into();
        if name.is_empty() || name.len() > MAX_RESULT_FIELD_NAME_BYTES {
            return Err(agent_err!(InvalidRequest, "result field name is invalid"));
        }
        value.validate()?;
        if !self.fields.contains_key(&name) && self.fields.len() >= MAX_RESULT_FIELDS {
            return Err(agent_err!(InvalidRequest, "result has too many fields"));
        }
        self.fields.insert(name, value);
        if self.structure_bytes() > MAX_RESULT_STRUCTURE_BYTES {
            return Err(agent_err!(InvalidRequest, "result fields are too large"));
        }
        Ok(self)
    }

    /// Sets the body to inline text.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `text` exceeds
    /// [`MAX_RESULT_INLINE_BYTES`]; store it as a blob instead.
    pub fn with_text(mut self, text: impl Into<String>) -> Result<Self, Error> {
        let text = text.into();
        if text.len() > MAX_RESULT_INLINE_BYTES {
            return Err(agent_err!(
                InvalidRequest,
                "inline result text is too large"
            ));
        }
        self.body = Some(ResultBody::Text(text));
        Ok(self)
    }

    /// Sets the body to a stored blob.
    #[must_use]
    pub fn with_blob(mut self, blob: BlobRef) -> Self {
        self.body = Some(ResultBody::Blob(blob));
        self
    }

    /// Returns the fields, ordered by name.
    pub const fn fields(&self) -> &BTreeMap<String, FieldValue> {
        &self.fields
    }

    /// Returns one field.
    pub fn field(&self, name: &str) -> Option<&FieldValue> {
        self.fields.get(name)
    }

    /// Returns the body, if any.
    pub const fn body(&self) -> Option<&ResultBody> {
        self.body.as_ref()
    }

    /// Returns whether the tool omitted requested data, in the body or the fields.
    pub const fn truncation(&self) -> Truncation {
        if self.fields_cut {
            Truncation::Truncated
        } else {
            self.truncation
        }
    }

    /// Returns whether the body lacks requested data.
    pub const fn body_truncation(&self) -> Truncation {
        self.truncation
    }

    /// Returns why the result is truncated, or what else is wrong with it.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    /// Returns what is known of the process output behind the body.
    pub const fn raw_output(&self) -> Option<RawOutput> {
        self.raw
    }

    /// Returns what all fields count together.
    pub fn structure_bytes(&self) -> usize {
        self.fields.values().map(FieldValue::bytes).sum()
    }

    /// Returns the bytes of the fields and an inline body.
    pub fn held_bytes(&self) -> usize {
        let body = match &self.body {
            Some(ResultBody::Text(text)) => text.len(),
            Some(ResultBody::Blob(_)) | None => 0,
        };
        self.structure_bytes() + body
    }
}

impl fmt::Debug for ScriptResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ScriptResult")
            .field("fields", &self.fields)
            .field("body", &self.body)
            .field("truncation", &self.truncation())
            .field("reason", &self.reason)
            .field("raw", &self.raw)
            .finish()
    }
}

/// An authorized handle to the full output of one committed call.
///
/// Only the engine grants handles, for calls of the current invocation or of
/// prior script output on the current branch ancestry; it names a call, never
/// a raw digest or path.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct OutputHandle(ToolCallId);

impl OutputHandle {
    /// Grants a handle to the output of `call`. Engine use only.
    pub const fn grant(call: ToolCallId) -> Self {
        Self(call)
    }

    /// Returns the call whose output the handle reads.
    pub const fn call_id(self) -> ToolCallId {
        self.0
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ScriptResult>();
    assert_send_sync::<OutputHandle>();
};
