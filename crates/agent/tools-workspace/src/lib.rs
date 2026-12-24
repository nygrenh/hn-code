//! Built-in workspace tools for the agent turn engine.
//!
//! [`WorkspaceTools`] is the registry of `read_file`, `search`, `find_files`,
//! `edit`, `write` and `run_command`. Each tool parses its JSON arguments strictly (unknown
//! fields are refused), runs filesystem work on the context's blocking pool and
//! processes through the context's executor, and reports model-actionable
//! failures (bad arguments, path escapes, size bounds, no or ambiguous match)
//! as [`agent::ToolStatus::Error`] outcomes rather than errors.
//!
//! Error kinds: `InvalidArguments`, `PathEscape`, `NotFound`, `TooLarge`,
//! `Changed` (the file is no longer what a write replaces), `NoMatch`, `Ambiguous`, `NotText`, `Io`, `Busy` (the blocking pool is full) and
//! `ResourceBusy` (no worker became free before the call's deadline) become error outcomes;
//! `Blobs`, `Command` and `Internal` are returned as
//! [`agent::Error`]s.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    tools_workspace_err {
        InvalidArguments,
        PathEscape,
        NotFound,
        TooLarge,
        Changed,
        NoMatch,
        Ambiguous,
        NotText,
        Io,
        Busy,
        ResourceBusy,
        Blobs,
        Command,
        Internal
    }
);

pub use edit::EditTool;
pub use find_files::FindFilesTool;
pub use read_file::ReadFileTool;
pub use registry::WorkspaceTools;
pub use run_command::RunCommandTool;
pub use search::SearchTool;
pub use write::WriteTool;

mod args;
mod bounded;
mod diff;
mod edit;
mod find_files;
mod glob;
mod read_file;
mod registry;
mod report;
mod run_command;
mod search;
mod seen;
mod shape;
mod walk;
mod write;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
