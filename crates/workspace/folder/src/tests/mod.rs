use crate::prelude::*;

use crate::{OperationControl, RepositoryPath, ScratchPath, WorkspacePath};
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
fn scratch_paths_stay_in_their_folder_and_may_hold_git_repositories() {
    for bad in ["/etc/passwd", "..", "a/../b", "a\0b"] {
        ScratchPath::new(bad).expect_err(bad);
    }
    let path = ScratchPath::new("./clone/.git/config").expect("a repository in scratch");
    assert_eq!(path.as_path(), Path::new("clone/.git/config"));
    assert_eq!(path.to_string(), "clone/.git/config");
    assert!(ScratchPath::new(".").expect("root").is_root());
    let escape = ScratchPath::new("../x").expect_err("escape");
    assert_eq!(
        escape.to_string(),
        "scratch folder path leaves the scratch folder"
    );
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

#[cfg(windows)]
#[test]
fn drive_and_verbatim_spellings_locate_the_same_path() {
    use crate::{FileLimits, LocalWorkspaceHandle, WorkspaceHandle};
    let base = std::env::temp_dir().join(format!("hn-code-locate-{}", std::process::id()));
    std::fs::create_dir_all(base.join("root/src")).expect("root");
    let root = base.join("root");
    let handle = LocalWorkspaceHandle::open(&root, FileLimits::DEFAULT).expect("handle");
    let verbatim = std::fs::canonicalize(&root).expect("verbatim");
    let want = WorkspacePath::new("src/a.rs").expect("path");
    for given in [root.join("src/a.rs"), verbatim.join("src").join("a.rs")] {
        assert_eq!(handle.locate(&given).expect("inside"), want, "{given:?}");
    }
    for outside in [
        base.join("root2"),
        PathBuf::from("\\\\src"),
        PathBuf::from("C:src"),
    ] {
        let error = handle.locate(&outside).expect_err("outside");
        assert_eq!(error.kind(), ErrorKind::PathEscape, "{outside:?}");
    }
    std::fs::remove_dir_all(&base).expect("cleanup");
}
