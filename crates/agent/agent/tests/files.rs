//! Script file requests, answers, errors and the read ledger through the public API.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test assertions and fixtures"
)]

use base::BoxFuture;
use hn_code_agent::{
    FileAccess, FileCounts, FileData, FileError, FileErrorKind, FileForm, FilePlace, FileReply,
    FileRequest, FileVersion, ReadLedger, ScratchChange, ScriptFiles, ScriptFolders,
    re_exports::{BlobDigest, CancellationToken, FileStamp, ScratchPath, WorkspacePath},
};
use std::{collections::HashMap, error::Error as _, io, sync::Mutex};

/// Holds one project file and answers scratch writes without storing them.
struct OneFile {
    folders: ScriptFolders,
    counts: Mutex<FileCounts>,
}

impl OneFile {
    fn new() -> Self {
        Self {
            folders: ScriptFolders {
                project: String::from("/project"),
                scratch: String::from("/scratch"),
                access: FileAccess::ReadWrite,
            },
            counts: Mutex::default(),
        }
    }
}

impl ScriptFiles for OneFile {
    fn folders(&self) -> &ScriptFolders {
        &self.folders
    }

    fn locate(&self, path: &str) -> Result<FilePlace, FileError> {
        let refused = |error| {
            FileError::new(FileErrorKind::Permission, "outside the project").with_source(error)
        };
        match path.strip_prefix("/scratch/") {
            Some(rest) => ScratchPath::new(rest).map(FilePlace::Scratch),
            None => WorkspacePath::new(path).map(FilePlace::Project),
        }
        .map_err(refused)
    }

    fn call<'a>(
        &'a self,
        request: FileRequest,
        cancellation: CancellationToken,
    ) -> BoxFuture<'a, Result<FileReply, FileError>> {
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(FileError::new(FileErrorKind::Other, "stopped"));
            }
            let mut counts = self.counts.lock().unwrap();
            match request {
                FileRequest::Read { .. } => {
                    counts.files_read += 1;
                    Ok(FileReply::Text(String::from("secret text")))
                }
                FileRequest::Change(ScratchChange::Write { data, .. }) => {
                    counts.scratch_writes += 1;
                    counts.scratch_bytes += data.as_bytes().len() as u64;
                    Ok(FileReply::Written(data.written()))
                }
                _ => Err(FileError::new(FileErrorKind::NotFound, "no such file")),
            }
        })
    }

    fn counts(&self) -> FileCounts {
        *self.counts.lock().unwrap()
    }
}

#[derive(Default)]
struct MapLedger(Mutex<HashMap<WorkspacePath, FileVersion>>);

impl ReadLedger for MapLedger {
    fn record(&self, path: &WorkspacePath, version: FileVersion) {
        self.0.lock().unwrap().insert(path.clone(), version);
    }

    fn last(&self, path: &WorkspacePath) -> Option<FileVersion> {
        self.0.lock().unwrap().get(path).copied()
    }
}

#[tokio::test]
async fn a_script_reads_and_writes_through_the_object_safe_port() {
    let files: &dyn ScriptFiles = &OneFile::new();
    let place = files.locate("src/a.rs").expect("in the project");
    assert!(matches!(place, FilePlace::Project(_)));
    let read = FileRequest::Read {
        place,
        form: FileForm::Text,
    };
    let reply = files.call(read, CancellationToken::new()).await;
    assert_eq!(format!("{:?}", reply.expect("read")), "Text { bytes: 11 }");

    let FilePlace::Scratch(path) = files.locate("/scratch/a.txt").expect("in scratch") else {
        panic!("a scratch path");
    };
    let write = FileRequest::Change(ScratchChange::Write {
        path,
        data: FileData::Text(String::from("née")),
    });
    assert!(
        !format!("{write:?}").contains("née"),
        "content stays out of logs"
    );
    let reply = files.call(write, CancellationToken::new()).await;
    assert_eq!(reply.expect("written"), FileReply::Written(3));
    let counts = files.counts();
    assert_eq!(
        (
            counts.files_read,
            counts.scratch_writes,
            counts.scratch_bytes
        ),
        (1, 1, 4)
    );
}

#[test]
fn a_file_error_keeps_its_kind_text_and_source() {
    let files = OneFile::new();
    let error = files.locate("../x").expect_err("outside");
    assert_eq!(error.kind(), FileErrorKind::Permission);
    assert_eq!(error.to_string(), "outside the project");
    assert!(error.source().is_some());
}

/// The version of a file holding `text`, written a moment after any earlier one.
fn version(path: &std::path::Path, text: &str) -> io::Result<FileVersion> {
    std::fs::write(path, text)?;
    let stamp = FileStamp::from(&std::fs::metadata(path)?);
    Ok(FileVersion::read_whole(
        stamp,
        BlobDigest::of(text.as_bytes()),
    ))
}

#[test]
fn a_ledger_tells_a_changed_file_from_a_touched_one() {
    let path = std::env::temp_dir().join(format!("hn-code-ledger-{}", std::process::id()));
    let first = version(&path, "one").unwrap();
    let longer = version(&path, "longer").unwrap();
    std::fs::remove_file(&path).unwrap();

    let ledger: &dyn ReadLedger = &MapLedger::default();
    let name = WorkspacePath::new("a.txt").unwrap();
    assert_eq!(ledger.last(&name), None);
    ledger.record(&name, first);
    let seen = ledger.last(&name).expect("recorded");
    assert!(seen.is_same(&first));
    assert!(!seen.is_same(&longer), "other content");
    let touched = FileVersion::read_whole(*longer.stamp(), *first.digest().unwrap());
    assert!(seen.is_same(&touched), "same content with another stamp");
    let partial = FileVersion::stamped(*longer.stamp());
    assert!(
        !seen.is_same(&partial),
        "without a digest the stamp decides"
    );
}
