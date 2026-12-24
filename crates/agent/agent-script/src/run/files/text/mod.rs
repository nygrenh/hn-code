//! What a script reads when Python cannot do something with a file.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::FileAccess;
use frame_protocol::{FileFailure, FileFailureKind, MAX_FILE_FAILURE_BYTES};

pub(super) fn failure(kind: FileFailureKind, text: impl Into<String>) -> FileFailure {
    let mut text = text.into();
    text.truncate(text.floor_char_boundary(MAX_FILE_FAILURE_BYTES));
    FileFailure { kind, text }
}

fn refused(text: impl Into<String>) -> FileFailure {
    failure(FileFailureKind::Permission, text)
}

pub(super) fn read_only() -> FileFailure {
    refused("files, also those in SCRATCH, cannot be changed in \"Answer questions\" mode.")
}

pub(super) fn only_scratch() -> FileFailure {
    refused("project files cannot be changed in \"Plan first\" mode. Write in SCRATCH instead.")
}

pub(super) fn no_write_tool() -> FileFailure {
    refused("project files cannot be written: the write tool is not available.")
}

pub(super) fn open_for_writing(path: &str) -> FileFailure {
    refused(format!(
        "cannot open project file '{path}' for writing. Use Path('{path}').write_text(text); it \
         asks for approval if needed."
    ))
}

pub(super) fn append(path: &str) -> FileFailure {
    refused(format!(
        "cannot append to project file '{path}'. Read it, add your text, then call \
         Path('{path}').write_text(text)."
    ))
}

pub(super) fn make_folder(path: &str) -> FileFailure {
    refused(format!(
        "cannot create project folder '{path}' from Python. write_text creates missing parent \
         folders; for an empty folder use tools.run_command."
    ))
}

pub(super) fn remove() -> FileFailure {
    refused("cannot delete or rename project files from Python. Use tools.run_command.")
}

pub(super) fn move_between() -> FileFailure {
    failure(
        FileFailureKind::CrossDevice,
        "cannot move files between SCRATCH and the project from Python. Use tools.run_command.",
    )
}

pub(super) fn binary(path: &str) -> FileFailure {
    failure(
        FileFailureKind::Other,
        format!(
            "'{path}' would not be UTF-8 text. Write it to SCRATCH, then copy it with \
             tools.run_command."
        ),
    )
}

pub(super) fn encoded_too_large(path: &str) -> FileFailure {
    failure(
        FileFailureKind::TooLarge,
        format!(
            "the text for '{path}' is too large once encoded. Write it to SCRATCH and copy it \
             with tools.run_command."
        ),
    )
}

pub(super) fn command_active(path: &str) -> FileFailure {
    failure(
        FileFailureKind::Other,
        format!(
            "cannot write '{path}' while tools.run_command from this script is unfinished. Await \
             it first."
        ),
    )
}

pub(super) fn too_many_calls(path: &str) -> FileFailure {
    failure(
        FileFailureKind::Other,
        format!("cannot write '{path}': too many calls pending. Await them first."),
    )
}

/// `path` came from a listing that could not show the real name.
pub(super) fn not_utf8_name(path: &str, access: FileAccess) -> FileFailure {
    // Commands run only where the project may change.
    let instead = match access {
        FileAccess::ReadWrite => " Use tools.run_command.",
        FileAccess::ScratchOnly | FileAccess::ReadOnly => "",
    };
    failure(
        FileFailureKind::Other,
        format!(
            "'{path}' has U+FFFD in its name, which stands for bytes that are not UTF-8. Python \
             cannot name such a file here.{instead}"
        ),
    )
}

pub(super) fn listing_too_large(path: &str) -> FileFailure {
    failure(
        FileFailureKind::TooLarge,
        format!(
            "the names in '{path}' are too long to list at once. List a subfolder, or use \
             tools.find_files, which skips git-ignored files."
        ),
    )
}

pub(super) fn resolved_too_long(path: &str) -> FileFailure {
    failure(
        FileFailureKind::TooLarge,
        format!("the real path of '{path}' is too long."),
    )
}

pub(super) fn is_folder(path: &str) -> FileFailure {
    failure(
        FileFailureKind::IsDirectory,
        format!("'{path}' is a folder."),
    )
}
