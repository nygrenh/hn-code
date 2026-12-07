use crate::prelude::*;

use crate::{
    BranchName, CommitMessage, DiffLimits, OperationControl, PrepareRequest, RepositoryPath,
    Revision, StatusEntry, WorkspacePath, WorkspaceStatus, WorktreePath,
};
use id_base::SessionId;
use runtime_base::CancellationToken;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn branch_name_rejects_option_like_and_revision_syntax() {
    for bad in [
        "",
        "-force",
        "bad..branch",
        "bad@{x",
        "@",
        "/lead",
        "trail/",
        "x.lock",
        "a//b",
        "a/.b",
        ".hidden",
        "sp ace",
        "co:lon",
        "tab\t",
    ] {
        assert_eq!(
            BranchName::new(bad).expect_err(bad).kind(),
            ErrorKind::InvalidRequest { field: "branch" },
            "{bad:?}"
        );
    }
    let branch = BranchName::try_from("hn-code/valid").expect("valid branch");
    assert_eq!(branch.to_ref(), "refs/heads/hn-code/valid");
}

#[test]
fn session_branch_embeds_slug_and_session_id() {
    let session = SessionId::from_bytes([7; 16]);
    let branch = BranchName::for_session("my-app", session).expect("session branch");
    assert_eq!(branch.as_str(), format!("hn-code/my-app/{session}"));
    for bad in ["", "Upper", "has/slash", "dot.dot", &"x".repeat(49)] {
        BranchName::for_session(bad, session).expect_err("bad slug");
    }
}

#[test]
fn revision_accepts_only_full_lowercase_hashes() {
    Revision::new(HASH).expect("sha-1");
    Revision::new("a".repeat(64)).expect("sha-256");
    for bad in [
        HASH.get(..39).expect("prefix"),
        &HASH.to_uppercase(),
        "HEAD",
        "-0123",
        &"g".repeat(40),
    ] {
        Revision::new(bad).expect_err(bad);
    }
}

#[test]
fn commit_message_rejects_blank_nul_and_oversized() {
    CommitMessage::new("fix: thing").expect("message");
    for bad in [" \n".to_owned(), "a\0b".to_owned(), "x".repeat(4097)] {
        CommitMessage::new(bad).expect_err("bad message");
    }
}

#[test]
fn locations_must_be_absolute_and_normalized() {
    for bad in ["relative", "/a/../b", "/a/./b", "/a/b/", "/"] {
        WorktreePath::new(bad).expect_err(bad);
    }
    RepositoryPath::new("relative").expect_err("relative repository");
    RepositoryPath::new("/a/./b").expect_err("dot in repository");
    let worktree = WorktreePath::in_session_dir(Path::new("/data/sessions/s1")).expect("derived");
    assert_eq!(worktree.as_path(), Path::new("/data/sessions/s1/worktree"));
}

#[test]
fn prepare_request_rejects_worktree_inside_repository() {
    let repository = RepositoryPath::new("/repo").expect("repository");
    let branch = BranchName::new("hn-code/p/s").expect("branch");
    let base = Revision::new(HASH).expect("base");
    for inside in ["/repo", "/repo/sub"] {
        PrepareRequest::new(
            repository.clone(),
            WorktreePath::new(inside).expect("path"),
            branch.clone(),
            base.clone(),
        )
        .expect_err(inside);
    }
    PrepareRequest::new(
        repository,
        WorktreePath::new("/repository-other").expect("path"),
        branch,
        base,
    )
    .expect("sibling with a shared name prefix is outside");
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
fn status_and_limits_validate_their_inputs() {
    StatusEntry::new(*b"XX", "a".to_owned(), None).expect_err("unknown code");
    StatusEntry::new(*b"??", String::new(), None).expect_err("empty path");
    let entry = StatusEntry::new(*b"??", "new.txt".to_owned(), None).expect("entry");
    assert!(entry.is_untracked());
    assert!(!WorkspaceStatus::complete(vec![entry]).is_clean());
    assert!(!WorkspaceStatus::truncated(Vec::new()).is_clean());
    assert!(WorkspaceStatus::complete(Vec::new()).is_clean());
    DiffLimits::new(0, 10).expect_err("zero inline");
    DiffLimits::new(11, 10).expect_err("inline above total");
}

#[test]
fn public_values_are_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<OperationControl>();
    assert_send_sync::<crate::PreparedWorkspace>();
    assert_send_sync::<crate::Inspection>();
    assert_send_sync::<crate::LocalWorkspaceHandle>();
    assert_send_sync::<Box<dyn crate::Workspace>>();
    assert_send_sync::<Box<dyn crate::WorkspaceHandle>>();
}
