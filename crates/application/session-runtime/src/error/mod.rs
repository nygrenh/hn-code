use crate::prelude::*;

impl Error {
    /// Error for a rejected value in `field`.
    pub fn invalid_field(field: &'static str) -> Self {
        session_runtime_err!(Invalid { field }, "invalid field")
    }
}
