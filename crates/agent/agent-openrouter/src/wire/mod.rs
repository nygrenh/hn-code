//! OpenRouter wire types. Serde stays here, away from `agent` types.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

pub(crate) mod catalog;
pub(crate) mod request;
pub(crate) mod stream;
