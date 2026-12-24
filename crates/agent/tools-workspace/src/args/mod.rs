//! Strict argument parsing and the path forms tools report.
use crate::prelude::*;

use agent::{ToolArgs, ToolPorts};
use folder::WorkspacePath;
use json_base::serde_json::{self, Value};
use serde::{Deserialize, de::DeserializeOwned};
use std::{collections::BTreeMap, path::Path};

use crate::bounded::check;

/// The field of a file tool that names what it acts on.
const PATH: &str = "path";

#[derive(Deserialize)]
struct Named {
    #[serde(default)]
    path: Option<String>,
}

/// The path a file tool's arguments name, whatever else they hold.
pub(crate) fn named_path(args: &ToolArgs) -> Option<String> {
    parse::<Named>(args).ok()?.path
}

/// Parses `args` into `T`; unknown fields, wrong types and missing fields are refused.
pub(crate) fn parse<T: DeserializeOwned>(args: &ToolArgs) -> Result<T, Error> {
    serde_json::from_str(args.as_str()).map_err(|source| {
        let message = format!("invalid arguments: {source}");
        tools_workspace_err!(InvalidArguments, message, source)
    })
}

/// Makes an absolute `path` inside the project relative, so rules and clients see one spelling.
///
/// Relative and malformed arguments stay as they are; the tool itself judges them.
pub(crate) async fn relative_path(ports: ToolPorts<'_>, args: ToolArgs) -> Result<ToolArgs, Error> {
    let Some(path) = named_path(&args) else {
        return Ok(args);
    };
    if !Path::new(&path).is_absolute() {
        return Ok(args);
    }
    let path = check(&ports, "locate-path", move |workspace| {
        let located = workspace.locate(Path::new(&path)).map_err(from_folder)?;
        Ok(slash_path(&located))
    })
    .await?;
    let mut fields: BTreeMap<String, Value> = parse(&args)?;
    fields.insert(PATH.to_owned(), Value::String(path));
    written(&fields)
}

/// `fields` as the argument text of a call.
pub(crate) fn written(fields: &impl serde::Serialize) -> Result<ToolArgs, Error> {
    let text = serde_json::to_string(fields)
        .map_err(|error| tools_workspace_err!(Internal, "arguments could not be written", error))?;
    ToolArgs::try_new(text)
        .map_err(|error| tools_workspace_err!(InvalidArguments, "arguments are too large", error))
}

/// Validates a model-supplied path relative to the folder root.
pub(crate) fn workspace_path(path: &str) -> Result<WorkspacePath, Error> {
    WorkspacePath::new(path).map_err(from_folder)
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
pub(crate) fn from_folder(error: folder::Error) -> Error {
    let kind = match error.kind() {
        folder::ErrorKind::PathEscape => ErrorKind::PathEscape,
        folder::ErrorKind::NotFound => ErrorKind::NotFound,
        folder::ErrorKind::TooLarge { .. } => ErrorKind::TooLarge,
        folder::ErrorKind::InvalidRequest { .. }
        | folder::ErrorKind::Exists
        | folder::ErrorKind::IsDirectory
        | folder::ErrorKind::NotDirectory => ErrorKind::InvalidArguments,
        folder::ErrorKind::Io => ErrorKind::Io,
        _ => ErrorKind::Internal,
    };
    let message = error.message().to_owned();
    error_base::translate(error, kind, message)
}
