//! Typed input and result declarations of the built-in tools, for script stubs.
//!
//! The engine adds `call_id`, `truncated`, `reason` and the text body to every result; a
//! signature lists only the fields a tool sets itself.
use crate::prelude::*;

use agent::{
    BodyKind, FieldDecl, FieldType, ItemType, MAX_RESULT_FIELD_TEXT_BYTES,
    MAX_RESULT_STRUCTURE_BYTES, Presence, RecordDecl, Records, ToolSignature,
};

/// Most bytes the lists of one result take; the rest is left for its other fields.
pub(crate) const MAX_LIST_BYTES: usize =
    MAX_RESULT_STRUCTURE_BYTES - 2 * MAX_RESULT_FIELD_TEXT_BYTES;

/// The type of a declared field.
#[derive(Clone, Copy)]
pub(crate) enum Ty {
    Bool,
    Int,
    Text,
    Records(&'static Record),
}

/// A record type, shared by every tool that returns it.
pub(crate) struct Record {
    pub(crate) name: &'static str,
    pub(crate) fields: &'static [Decl],
}

impl Record {
    /// An empty list of this record.
    pub(crate) fn list(&self) -> Records {
        Records::new(self.fields.iter().map(|(name, ..)| *name))
    }
}

/// A declared field: name, type, presence and a one-line doc.
pub(crate) type Decl = (&'static str, Ty, Presence, &'static str);

pub(crate) const REQ: Presence = Presence::Required;
pub(crate) const OPT: Presence = Presence::Optional;

/// Builds a signature from input and result declarations.
pub(crate) fn signature(
    input: &[Decl],
    output: &[Decl],
    body: BodyKind,
) -> Result<ToolSignature, Error> {
    ToolSignature::try_new(fields(input)?, fields(output)?, body).map_err(invalid)
}

fn fields(list: &[Decl]) -> Result<Vec<FieldDecl>, Error> {
    list.iter()
        .map(|(name, ty, presence, doc)| {
            let ty = match ty {
                Ty::Bool => FieldType::Bool,
                Ty::Int => FieldType::Int,
                Ty::Text => FieldType::Text,
                Ty::Records(record) => {
                    let record = RecordDecl::try_new(record.name, fields(record.fields)?);
                    FieldType::List(ItemType::Record(record.map_err(invalid)?))
                }
            };
            FieldDecl::try_new(*name, ty, *presence, None, *doc).map_err(invalid)
        })
        .collect()
}

fn invalid(error: agent::Error) -> Error {
    tools_workspace_err!(Internal, "built-in tool signature is invalid", error)
}
