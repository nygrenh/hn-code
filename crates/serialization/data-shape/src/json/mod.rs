//! JSON read as a stream of tokens, never as a tree.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

pub(crate) use collect::{add_number, add_record};
pub(crate) use document::{Document, NotJson, describe as describe_document};

mod collect;
mod document;
mod records;
mod scan;
