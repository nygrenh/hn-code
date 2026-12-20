//! The typed result a script receives from a tool call.
use crate::prelude::*;

use id_base::ToolCallId;
use std::{collections::BTreeMap, fmt};

/// Largest number of metadata fields of one [`ScriptResult`].
pub const MAX_RESULT_FIELDS: usize = 32;

/// Largest metadata field name, in bytes.
pub const MAX_RESULT_FIELD_NAME_BYTES: usize = 64;

/// Largest text metadata value, in bytes.
pub const MAX_RESULT_FIELD_TEXT_BYTES: usize = 1024;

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

/// A bounded metadata value.
#[derive(Clone, Eq, PartialEq)]
pub enum FieldValue {
    /// No value.
    Null,
    /// A flag.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// Short text, at most [`MAX_RESULT_FIELD_TEXT_BYTES`].
    Text(String),
}

impl fmt::Debug for FieldValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => formatter.write_str("Null"),
            Self::Bool(value) => formatter.debug_tuple("Bool").field(value).finish(),
            Self::Int(value) => formatter.debug_tuple("Int").field(value).finish(),
            Self::Text(text) => formatter
                .debug_struct("Text")
                .field("bytes", &text.len())
                .finish(),
        }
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
}

impl ScriptResult {
    /// Creates a result with no fields and no body.
    pub const fn new(truncation: Truncation) -> Self {
        Self {
            fields: BTreeMap::new(),
            body: None,
            truncation,
        }
    }

    /// Adds or replaces a metadata field.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for an empty or long name, long
    /// text, or more than [`MAX_RESULT_FIELDS`] fields. `self` is consumed.
    pub fn with_field(mut self, name: impl Into<String>, value: FieldValue) -> Result<Self, Error> {
        let name = name.into();
        if name.is_empty() || name.len() > MAX_RESULT_FIELD_NAME_BYTES {
            return Err(agent_err!(InvalidRequest, "result field name is invalid"));
        }
        if matches!(&value, FieldValue::Text(text) if text.len() > MAX_RESULT_FIELD_TEXT_BYTES) {
            return Err(agent_err!(InvalidRequest, "result field text is too large"));
        }
        if !self.fields.contains_key(&name) && self.fields.len() >= MAX_RESULT_FIELDS {
            return Err(agent_err!(InvalidRequest, "result has too many fields"));
        }
        self.fields.insert(name, value);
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

    /// Returns the metadata fields, ordered by name.
    pub const fn fields(&self) -> &BTreeMap<String, FieldValue> {
        &self.fields
    }

    /// Returns one metadata field.
    pub fn field(&self, name: &str) -> Option<&FieldValue> {
        self.fields.get(name)
    }

    /// Returns the body, if any.
    pub const fn body(&self) -> Option<&ResultBody> {
        self.body.as_ref()
    }

    /// Returns whether the tool omitted requested data.
    pub const fn truncation(&self) -> Truncation {
        self.truncation
    }
}

impl fmt::Debug for ScriptResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ScriptResult")
            .field("fields", &self.fields)
            .field("body", &self.body)
            .field("truncation", &self.truncation)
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
