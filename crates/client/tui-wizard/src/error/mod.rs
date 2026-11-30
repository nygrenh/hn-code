use crate::prelude::*;

impl Error {
    /// A terminal write or query failed.
    pub(crate) fn io(message: &'static str, source: std::io::Error) -> Self {
        tui_wizard_err!(Io, message, source)
    }

    /// Switching a terminal mode failed.
    pub(crate) fn mode(message: &'static str, source: std::io::Error) -> Self {
        tui_wizard_err!(Mode, message, source)
    }
}
