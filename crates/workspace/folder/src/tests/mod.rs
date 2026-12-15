use crate::prelude::*;

use crate::{OperationControl, RepositoryPath, WorkspacePath};
use runtime_base::CancellationToken;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[test]
fn locations_must_be_absolute_and_normalized() {
    for bad in ["relative", "/a/../b", "/a/./b", "/a/b/"] {
        RepositoryPath::new(bad).expect_err(bad);
    }
}

#[test]
fn workspace_path_rejects_escapes_and_git_metadata() {
    for bad in [
        "..",
        "a/../../b",
        "a/..",
        "/etc/passwd",
        ".git",
        "a/.git/config",
    ] {
        assert_eq!(
            WorkspacePath::new(bad).expect_err(bad).kind(),
            ErrorKind::PathEscape,
            "{bad:?}"
        );
    }
    let path = WorkspacePath::new("./src/./lib.rs").expect("normalized");
    assert_eq!(path.as_path(), Path::new("src/lib.rs"));
    assert!(WorkspacePath::new("").expect("root").is_root());
    assert!(WorkspacePath::new(".").expect("root").is_root());
    let deep = PathBuf::from_iter(std::iter::repeat_n("d", 257));
    WorkspacePath::new(deep).expect_err("too deep");
}

#[test]
fn operation_control_reports_expiry_and_cancellation() {
    let token = CancellationToken::new();
    OperationControl::with_timeout(Duration::ZERO, token.clone()).expect_err("zero timeout");
    let live =
        OperationControl::with_timeout(Duration::from_secs(60), token.clone()).expect("live");
    live.check().expect("not expired");
    let expired = OperationControl::new(Instant::now(), token.clone());
    assert_eq!(
        expired.check().expect_err("expired").kind(),
        ErrorKind::Timeout
    );
    token.cancel();
    assert_eq!(
        live.check().expect_err("cancelled").kind(),
        ErrorKind::Cancelled
    );
}

#[test]
fn public_values_are_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<OperationControl>();
    assert_send_sync::<crate::Changes>();
    assert_send_sync::<crate::LocalWorkspaceHandle>();
    assert_send_sync::<Box<dyn crate::ChangeTracker>>();
    assert_send_sync::<Box<dyn crate::WorkspaceHandle>>();
}
