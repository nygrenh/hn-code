//! Strict argument parsing and the path forms tools report.
use crate::prelude::*;

use agent::ToolArgs;
use json_base::serde_json;
use serde::de::DeserializeOwned;
use worktree::WorkspacePath;

/// Parses `args` into `T`; unknown fields, wrong types and missing fields are refused.
pub(crate) fn parse<T: DeserializeOwned>(args: &ToolArgs) -> Result<T, Error> {
    serde_json::from_str(args.as_str()).map_err(|source| {
        let message = format!("invalid arguments: {source}");
        tools_workspace_err!(InvalidArguments, message, source)
    })
}

/// Validates a model-supplied path relative to the worktree root.
pub(crate) fn workspace_path(path: &str) -> Result<WorkspacePath, Error> {
    WorkspacePath::new(path).map_err(from_worktree)
}

/// The `/`-separated form of `path`, as allow-rule globs and summaries use it.
pub(crate) fn slash_path(path: &WorkspacePath) -> String {
    let parts: Vec<String> = path
        .as_path()
        .iter()
        .map(|part| part.to_string_lossy().into_owned())
        .collect();
    if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    }
}

/// Keeps the handle's message: it is safe and tells the model what to fix.
pub(crate) fn from_worktree(error: worktree::Error) -> Error {
    let kind = match error.kind() {
        worktree::ErrorKind::PathEscape => ErrorKind::PathEscape,
        worktree::ErrorKind::NotFound => ErrorKind::NotFound,
        worktree::ErrorKind::TooLarge { .. } => ErrorKind::TooLarge,
        worktree::ErrorKind::InvalidRequest { .. } => ErrorKind::InvalidArguments,
        worktree::ErrorKind::Io => ErrorKind::Io,
        _ => ErrorKind::Internal,
    };
    let message = error.message().to_owned();
    error_base::translate(error, kind, message)
}
