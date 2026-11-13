//! Built-in workspace tools for the agent turn engine.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    #[cfg_attr(
        not(test),
        expect(unused_macros, reason = "tool implementations are not written yet")
    )]
    tools_workspace_err {
        InvalidArguments,
        PathEscape,
        Io,
        Command,
        Cancelled,
        Internal
    }
);

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
