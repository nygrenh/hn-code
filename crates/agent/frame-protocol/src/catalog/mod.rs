use crate::prelude::*;

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    #[serde(deserialize_with = "crate::codec::bounded_vec")]
    pub names: Vec<String>,
    pub stubs: String,
}

fn validate(catalog: &Catalog) -> Result<(), Error> {
    let mut names = BTreeSet::new();
    for name in &catalog.names {
        let mut bytes = name.bytes();
        if name.len() > 256
            || !bytes
                .next()
                .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
            || !bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            || name.starts_with("__")
            || matches!(
                name.as_str(),
                "False"
                    | "None"
                    | "True"
                    | "and"
                    | "as"
                    | "assert"
                    | "async"
                    | "await"
                    | "break"
                    | "class"
                    | "continue"
                    | "def"
                    | "del"
                    | "elif"
                    | "else"
                    | "except"
                    | "finally"
                    | "for"
                    | "from"
                    | "global"
                    | "if"
                    | "import"
                    | "in"
                    | "is"
                    | "lambda"
                    | "nonlocal"
                    | "not"
                    | "or"
                    | "pass"
                    | "raise"
                    | "return"
                    | "try"
                    | "while"
                    | "with"
                    | "yield"
            )
            || !names.insert(name)
        {
            return Err(frame_err!(InvalidEncoding, "invalid catalog name"));
        }
    }
    Ok(())
}

/// Encodes a catalog under the caller's transfer budget.
///
/// # Errors
/// Invalid name or encoding exceeding the budget.
/// # Panics
/// Does not panic.
pub fn encode_catalog(catalog: &Catalog, limit: usize) -> Result<Vec<u8>, Error> {
    validate(catalog)?;
    crate::codec::encode_payload(catalog, limit)
}

/// Decodes a complete catalog under the caller's transfer budget.
///
/// # Errors
/// Invalid or oversized catalog.
/// # Panics
/// Does not panic.
pub fn decode_catalog(bytes: &[u8], limit: usize) -> Result<Catalog, Error> {
    let catalog = crate::codec::decode_payload(bytes, limit)?;
    validate(&catalog)?;
    Ok(catalog)
}
