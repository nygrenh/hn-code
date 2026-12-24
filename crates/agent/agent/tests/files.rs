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
    FileRequest, ReadLedger, ScratchChange, ScriptFiles, ScriptFolders, Sighting, Standing,
    re_exports::{BlobDigest, CancellationToken, ScratchPath, WorkspacePath},
};
use std::{collections::HashMap, error::Error as _, sync::Mutex};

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
struct MapLedger(Mutex<HashMap<WorkspacePath, Sighting>>);

impl ReadLedger for MapLedger {
    fn record(&self, path: &WorkspacePath, sighting: Sighting) {
        self.0.lock().unwrap().insert(path.clone(), sighting);
    }

    fn compare(&self, path: &WorkspacePath, present: &BlobDigest) -> Standing {
        match self.0.lock().unwrap().get(path) {
            None => Standing::Unseen,
            Some(Sighting::Whole(version)) if version == present => Standing::Current,
            Some(_) => Standing::Changed,
        }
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

#[test]
fn a_ledger_is_used_through_its_object_safe_port() {
    let ledger: &dyn ReadLedger = &MapLedger::default();
    let name = WorkspacePath::new("a.txt").unwrap();
    let one = BlobDigest::of(b"one");
    assert_eq!(ledger.compare(&name, &one), Standing::Unseen);
    ledger.record(&name, Sighting::Whole(one));
    assert_eq!(ledger.compare(&name, &one), Standing::Current);
    let other = BlobDigest::of(b"other");
    assert_eq!(ledger.compare(&name, &other), Standing::Changed);
}
