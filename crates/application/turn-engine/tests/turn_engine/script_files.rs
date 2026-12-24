//! What a script's file ports reach: the adapter, its children and the parent's digest.

use agent::{
    FileAccess, FileCounts, FileError, FileErrorKind, FilePlace, FileReply, FileRequest,
    ReadLedger, ScriptFiles, ScriptFolders, Sighting, Standing,
    re_exports::BlobDigest,
    re_exports::{BoxFuture, CancellationToken, WorkspacePath},
};
use hn_code_turn_engine::TurnFact;
use std::{sync::Arc, time::Duration};

use crate::{children::log_provider, fixtures::*, tools::last_tool_result};

const COUNTS: FileCounts = FileCounts {
    files_read: 1,
    bytes_read: 2,
    listings: 3,
    scratch_writes: 4,
    scratch_bytes: 5,
};

/// Ports that answer nothing and report [`COUNTS`].
pub struct FakeFiles(ScriptFolders);

impl Default for FakeFiles {
    fn default() -> Self {
        Self(ScriptFolders {
            project: "/project".to_owned(),
            scratch: "/scratch".to_owned(),
            access: FileAccess::ReadOnly,
        })
    }
}

fn refused() -> FileError {
    FileError::new(FileErrorKind::Permission, "no files here")
}

impl ScriptFiles for FakeFiles {
    fn folders(&self) -> &ScriptFolders {
        &self.0
    }

    fn locate(&self, _path: &str) -> Result<FilePlace, FileError> {
        Err(refused())
    }

    fn call<'a>(
        &'a self,
        _request: FileRequest,
        _cancellation: CancellationToken,
    ) -> BoxFuture<'a, Result<FileReply, FileError>> {
        Box::pin(async { Err(refused()) })
    }

    fn counts(&self) -> FileCounts {
        COUNTS
    }
}

impl ReadLedger for FakeFiles {
    fn record(&self, _path: &WorkspacePath, _sighting: Sighting) {}

    fn compare(&self, _path: &WorkspacePath, _present: &BlobDigest) -> Standing {
        Standing::Unseen
    }
}

/// Runs a script with one `read` child; returns the digest's file counts and whether the
/// child had a ledger.
async fn run_script(files: bool) -> (event_records::FileCounts, bool, String) {
    let provider = log_provider(&[("read", "{}")]);
    let port = FakePort::new("hi");
    port.edit(|state| state.script_files = files);
    let reader = Arc::new(FakeTool::new(
        "read",
        read_effects(),
        Duration::from_secs(5),
        Behavior::Reply("body"),
    ));
    run_default(&provider, vec![reader.clone()], &port).await;
    let digest = port.facts().into_iter().find_map(|fact| match fact {
        TurnFact::ToolCallCompleted {
            child_digest: Some(digest),
            ..
        } => Some(digest),
        _ => None,
    });
    let ledgers = reader.ledgers.lock().expect("lock").clone();
    assert_eq!(ledgers.len(), 2, "prepare and invoke");
    assert_eq!(ledgers[0], ledgers[1]);
    let files = digest.expect("parent digest").files;
    (files, ledgers[0], last_tool_result(&provider))
}

#[tokio::test(start_paused = true)]
async fn a_script_with_files_passes_its_ledger_on_and_reports_its_counts() {
    let (counts, ledger, text) = run_script(true).await;
    assert_eq!(
        (counts.files_read, counts.bytes_read, counts.listings),
        (1, 2, 3)
    );
    assert_eq!((counts.scratch_writes, counts.scratch_bytes), (4, 5));
    assert!(ledger);
    assert!(text.contains("files in /project"), "{text}");
}

#[tokio::test(start_paused = true)]
async fn a_script_without_files_counts_nothing_and_has_no_ledger() {
    let (counts, ledger, text) = run_script(false).await;
    assert_eq!(counts, event_records::FileCounts::default());
    assert!(!ledger);
    assert!(!text.contains("files in"), "{text}");
}
