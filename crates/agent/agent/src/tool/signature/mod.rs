//! Typed input and output declarations of a native tool, for script stubs.
use crate::prelude::*;

use std::fmt;

/// Largest number of fields of one declaration list.
pub const MAX_SIGNATURE_FIELDS: usize = 32;

const MAX_FIELD_NAME_BYTES: usize = 64;
const MAX_FIELD_DOC_BYTES: usize = 512;

/// The type of one declared field.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FieldType {
    /// A flag.
    Bool,
    /// An integer.
    Int,
    /// Text.
    Text,
}

/// How a declared field may be absent.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Presence {
    /// Always present.
    Required,
    /// May be absent or null.
    Optional,
}

/// One declared field: name, type, presence, an optional upper bound and a doc line.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FieldDecl {
    name: String,
    ty: FieldType,
    presence: Presence,
    max: Option<u64>,
    doc: String,
}

impl FieldDecl {
    /// Validates a declaration. `max` bounds an integer value or a text length.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for an empty or long name, or a
    /// long or control-character doc line. No side effects.
    pub fn try_new(
        name: impl Into<String>,
        ty: FieldType,
        presence: Presence,
        max: Option<u64>,
        doc: impl Into<String>,
    ) -> Result<Self, Error> {
        let (name, doc) = (name.into(), doc.into());
        if !crate::text::is_label(&name, MAX_FIELD_NAME_BYTES)
            || doc.len() > MAX_FIELD_DOC_BYTES
            || doc.chars().any(char::is_control)
        {
            return Err(agent_err!(InvalidRequest, "field declaration is invalid"));
        }
        Ok(Self {
            name,
            ty,
            presence,
            max,
            doc,
        })
    }

    /// Returns the field name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the field type.
    pub const fn ty(&self) -> FieldType {
        self.ty
    }

    /// Returns whether the field may be absent.
    pub const fn presence(&self) -> Presence {
        self.presence
    }

    /// Returns the upper bound of an integer value or text length.
    pub const fn max(&self) -> Option<u64> {
        self.max
    }

    /// Returns the doc line.
    pub fn doc(&self) -> &str {
        &self.doc
    }
}

/// Whether a result carries a text body.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum BodyKind {
    /// No body.
    None,
    /// A text body, inline or stored.
    Text,
}

/// Declared input fields and result shape of a native tool.
#[derive(Clone, Eq, PartialEq)]
pub struct ToolSignature {
    input: Vec<FieldDecl>,
    output: Vec<FieldDecl>,
    body: BodyKind,
}

impl ToolSignature {
    /// Validates a signature.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when a list exceeds
    /// [`MAX_SIGNATURE_FIELDS`] or repeats a field name. No side effects.
    pub fn try_new(
        input: Vec<FieldDecl>,
        output: Vec<FieldDecl>,
        body: BodyKind,
    ) -> Result<Self, Error> {
        for list in [&input, &output] {
            let distinct = list.iter().enumerate().all(|(index, field)| {
                list.iter()
                    .take(index)
                    .all(|other| other.name != field.name)
            });
            if list.len() > MAX_SIGNATURE_FIELDS || !distinct {
                return Err(agent_err!(InvalidRequest, "tool signature is invalid"));
            }
        }
        Ok(Self {
            input,
            output,
            body,
        })
    }

    /// Returns the declared input fields.
    pub fn input(&self) -> &[FieldDecl] {
        &self.input
    }

    /// Returns the declared result metadata fields.
    pub fn output(&self) -> &[FieldDecl] {
        &self.output
    }

    /// Returns whether results carry a body.
    pub const fn body(&self) -> BodyKind {
        self.body
    }

    /// Checks `result` against the declared output shape.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidResponse`] for an undeclared or mistyped
    /// field, a missing required field, a value over its bound, or a body
    /// where none is declared. No side effects.
    pub fn check(&self, result: &ScriptResult) -> Result<(), Error> {
        let bad = || agent_err!(InvalidResponse, "tool result does not match its signature");
        if self.body == BodyKind::None && result.body().is_some() {
            return Err(bad());
        }
        for name in result.fields().keys() {
            if !self.output.iter().any(|decl| decl.name == *name) {
                return Err(bad());
            }
        }
        for decl in &self.output {
            let fits = match (result.field(&decl.name), decl.ty) {
                (None | Some(FieldValue::Null), _) => decl.presence == Presence::Optional,
                (Some(FieldValue::Bool(_)), FieldType::Bool) => true,
                (Some(FieldValue::Int(value)), FieldType::Int) => u64::try_from(*value)
                    .map_or(decl.max.is_none(), |v| decl.max.is_none_or(|max| v <= max)),
                (Some(FieldValue::Text(text)), FieldType::Text) => {
                    decl.max.is_none_or(|max| text.len() as u64 <= max)
                }
                _ => false,
            };
            if !fits {
                return Err(bad());
            }
        }
        Ok(())
    }
}

impl fmt::Debug for ToolSignature {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ToolSignature")
            .field("input", &self.input)
            .field("output", &self.output)
            .field("body", &self.body)
            .finish()
    }
}
