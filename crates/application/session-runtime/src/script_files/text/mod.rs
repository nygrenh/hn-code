//! What a script reads when a file request fails.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{error::Error as _, io, string::FromUtf8Error};

use agent::{FileError, FileErrorKind};

use super::ScriptFileLimits;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;
const GIB: u64 = 1024 * MIB;

/// `bytes` in the largest unit that keeps it whole, or rounded up to MiB.
fn size(bytes: u64) -> String {
    if bytes >= GIB && bytes.is_multiple_of(GIB) {
        format!("{} GiB", bytes / GIB)
    } else if bytes >= MIB {
        format!("{} MiB", bytes.div_ceil(MIB))
    } else {
        format!("{bytes} bytes")
    }
}

/// `count` with a comma between thousands.
fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

pub(super) fn outside(path: &str) -> FileError {
    FileError::new(
        FileErrorKind::Permission,
        format!("'{path}' is outside the project and SCRATCH."),
    )
}

pub(super) fn read_only() -> FileError {
    FileError::new(
        FileErrorKind::Permission,
        "files, also those in SCRATCH, cannot be changed in \"Answer questions\" mode.",
    )
}

pub(super) fn quota(limit: u64) -> FileError {
    FileError::new(
        FileErrorKind::TooLarge,
        format!(
            "SCRATCH is full ({}). Delete files you no longer need.",
            size(limit)
        ),
    )
}

pub(super) fn low_disk(limit: u64) -> FileError {
    FileError::new(
        FileErrorKind::TooLarge,
        format!(
            "less than {} of disk space would be left, so nothing was written to SCRATCH. Tell \
             the user that the disk is almost full.",
            size(limit)
        ),
    )
}

pub(super) fn too_large(path: &str, bytes: u64, limit: u64) -> FileError {
    FileError::new(
        FileErrorKind::TooLarge,
        format!(
            "'{path}' is {}; the limit is {}. Use tools.read_file with a line range, or \
             tools.search.",
            size(bytes),
            size(limit)
        ),
    )
}

pub(super) fn not_utf8(path: &str, error: FromUtf8Error) -> FileError {
    let at = error.utf8_error().valid_up_to();
    let byte = error.as_bytes().get(at).copied().unwrap_or_default();
    FileError::new(
        FileErrorKind::NotUtf8,
        format!("'{path}' is not UTF-8 text: byte 0x{byte:02x} in position {at}. Use read_bytes()."),
    )
    // Without the bytes, which can be the whole file.
    .with_source(error.utf8_error())
}

pub(super) fn cancelled() -> FileError {
    FileError::new(FileErrorKind::Other, "the script was stopped.")
}

pub(super) fn busy(error: runtime_base::Error) -> FileError {
    let text = match error.kind() {
        runtime_base::ErrorKind::Busy | runtime_base::ErrorKind::QueueTimeout => {
            "too much file work is running; try again."
        }
        _ => "the file request failed.",
    };
    FileError::new(FileErrorKind::Other, text).with_source(error)
}

/// Says why a listing gave nothing, `limit` being what it ran into.
fn listing(kind: FileErrorKind, path: &str, limit: &str) -> FileError {
    FileError::new(
        kind,
        format!(
            "'{path}' {limit}. List a subfolder, or use tools.find_files, which skips \
             git-ignored files."
        ),
    )
}

pub(super) fn timed_out(path: &str, lists: bool, limits: &ScriptFileLimits) -> FileError {
    let took = format!("took longer than {} seconds", limits.deadline.as_secs());
    if lists {
        listing(FileErrorKind::Other, path, &took)
    } else {
        FileError::new(FileErrorKind::Other, format!("'{path}' {took}."))
    }
}

/// The answer for a failed operation of the project or scratch folder on `path`.
pub(super) fn failed(
    path: &str,
    lists: bool,
    limits: &ScriptFileLimits,
    error: folder::Error,
) -> FileError {
    use folder::ErrorKind;
    let named = |kind, text: &str| FileError::new(kind, format!("'{path}' {text}"));
    let answer = match error.kind() {
        ErrorKind::NotFound => named(FileErrorKind::NotFound, "does not exist."),
        ErrorKind::Exists => named(FileErrorKind::Exists, "already exists."),
        ErrorKind::IsDirectory => named(FileErrorKind::IsDirectory, "is a folder."),
        ErrorKind::NotDirectory => named(FileErrorKind::NotDirectory, "is not a folder."),
        ErrorKind::PathEscape => FileError::new(
            FileErrorKind::Permission,
            format!(
                "'{path}' is outside the project and SCRATCH: {}.",
                error.message()
            ),
        ),
        ErrorKind::TooLarge { .. } if lists => listing(
            FileErrorKind::TooLarge,
            path,
            &format!("has more than {} entries", grouped(limits.list_entries)),
        ),
        ErrorKind::Timeout => timed_out(path, lists, limits),
        ErrorKind::Cancelled => cancelled(),
        _ => match error.source().and_then(|source| source.downcast_ref()) {
            Some(cause) => io_failure(path, cause),
            None => FileError::new(
                FileErrorKind::Other,
                format!("'{path}': {}.", error.message()),
            ),
        },
    };
    answer.with_source(error)
}

fn io_failure(path: &str, cause: &io::Error) -> FileError {
    let kind = match cause.kind() {
        io::ErrorKind::PermissionDenied => FileErrorKind::Permission,
        io::ErrorKind::CrossesDevices => FileErrorKind::CrossDevice,
        _ => FileErrorKind::Other,
    };
    FileError::new(kind, format!("'{path}': {}.", cause.kind()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_as_the_limits_are_written() {
        assert_eq!(grouped(250_000), "250,000");
        assert_eq!(grouped(1_000_000), "1,000,000");
        assert_eq!(grouped(999), "999");
        assert_eq!(size(16 * MIB), "16 MiB");
        assert_eq!(size(16 * MIB + 1), "17 MiB");
        assert_eq!(size(GIB), "1 GiB");
        assert_eq!(size(12), "12 bytes");
    }
}
