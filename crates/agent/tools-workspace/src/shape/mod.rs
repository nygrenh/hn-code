//! Typed input and result declarations of the built-in tools, for script stubs.
//!
//! The engine adds `text`, `output_ref`, `truncated` and `call_id` to every
//! result from the body, the truncation flag and the call; a signature lists
//! only the metadata fields a tool sets itself.
use crate::prelude::*;

use agent::{BodyKind, FieldDecl, FieldType, Presence, ToolSignature};

/// A declared field: name, type, presence and a one-line doc.
pub(crate) type Decl = (&'static str, FieldType, Presence, &'static str);

pub(crate) const REQ: Presence = Presence::Required;
pub(crate) const OPT: Presence = Presence::Optional;

/// Builds a signature from input and result declarations.
pub(crate) fn signature(
    input: &[Decl],
    output: &[Decl],
    body: BodyKind,
) -> Result<ToolSignature, Error> {
    let decls = |list: &[Decl]| {
        list.iter()
            .map(|(name, ty, presence, doc)| FieldDecl::try_new(*name, *ty, *presence, None, *doc))
            .collect::<Result<Vec<_>, _>>()
    };
    let invalid =
        |error| tools_workspace_err!(Internal, "built-in tool signature is invalid", error);
    ToolSignature::try_new(
        decls(input).map_err(invalid)?,
        decls(output).map_err(invalid)?,
        body,
    )
    .map_err(invalid)
}
