//! Translations into this crate's error vocabulary.
use crate::prelude::*;

impl Error {
    /// Error for a rejected value in `field`.
    pub(crate) fn invalid_field(field: &'static str) -> Self {
        master_endpoint_err!(Invalid { field }, "invalid field")
    }

    pub(crate) fn io(source: std::io::Error, message: &'static str) -> Self {
        master_endpoint_err!(Io, message, source)
    }
}
