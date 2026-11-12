use crate::prelude::*;

impl Error {
    /// An [`ErrorKind::Io`] failure of a [`TerminalBackend`](crate::TerminalBackend)
    /// implementation, keeping its source.
    pub fn backend<E>(source: E) -> Self
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        tui_inline_err!(Io, "terminal backend failed", source)
    }

    /// A terminal write or query failed.
    pub(crate) fn io(message: &'static str, source: std::io::Error) -> Self {
        tui_inline_err!(Io, message, source)
    }

    /// Switching a terminal mode failed.
    pub(crate) fn mode(message: &'static str, source: std::io::Error) -> Self {
        tui_inline_err!(Mode, message, source)
    }
}
