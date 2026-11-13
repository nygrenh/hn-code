//! Inspect, commit, apply and revision.
use crate::support::{Fixture, VecSink, control, git, head, prepare_request, workspace};
use worktree::{
    ApplyOutcome, ApplyRequest, BranchName, CommitMessage, CommitOutcome, DiffLimits, DiffOutput,
    DiffRequest, ErrorKind, InspectRequest, RepositoryPath, RevisionTarget, Workspace,
    WorktreePath,
};

async fn prepared(fixture: &Fixture) -> (RepositoryPath, WorktreePath) {
    let repository = fixture.repository().await;
    let request = prepare_request(fixture, &repository).await;
    workspace()
        .prepare(&request, &control())
        .await
        .expect("prepare");
    (repository, fixture.worktree())
}

async fn commit(worktree: &WorktreePath, file: &str, contents: &[u8]) -> CommitOutcome {
    tokio::fs::write(worktree.as_path().join(file), contents)
        .await
        .expect("write");
    let message = CommitMessage::new(format!("change {file}")).expect("message");
    workspace()
        .commit(worktree, &message, &control())
        .await
        .expect("commit")
}

#[tokio::test]
async fn inspect_reports_status_and_inline_diff() {
    let fixture = Fixture::new().await;
    let (repository, worktree) = prepared(&fixture).await;
    let base = head(repository.as_path()).await;
    tokio::fs::write(worktree.as_path().join("README"), b"changed\n")
        .await
        .expect("edit");
    tokio::fs::write(worktree.as_path().join("new.txt"), b"new\n")
        .await
        .expect("new");
    let request = InspectRequest::new(
        worktree.clone(),
        DiffRequest::AgainstBase {
            base: base.clone(),
            limits: DiffLimits::DEFAULT,
        },
    );
    let mut sink = VecSink::default();
    let inspection = workspace()
        .inspect(&request, &mut sink, &control())
        .await
        .expect("inspect");
    assert_eq!(inspection.head(), &base);
    let entries = inspection.status().entries();
    assert_eq!(entries.len(), 2);
    assert!(
        entries
            .iter()
            .any(|e| e.path() == "README" && e.worktree() == 'M')
    );
    assert!(
        entries
            .iter()
            .any(|e| e.path() == "new.txt" && e.is_untracked())
    );
    let DiffOutput::Inline(diff) = inspection.diff() else {
        panic!("small diff is inline");
    };
    assert!(diff.contains("+changed"));
    assert!(sink.0.is_empty());
    let truncated = workspace()
        .inspect(
            &InspectRequest::new(worktree, DiffRequest::Skip).with_max_status_entries(1),
            &mut sink,
            &control(),
        )
        .await
        .expect("bounded status");
    assert_eq!(truncated.status().entries().len(), 1);
    assert!(truncated.status().is_truncated());
}

#[tokio::test]
async fn inspect_streams_large_diff_to_sink_up_to_its_bound() {
    let fixture = Fixture::new().await;
    let (repository, worktree) = prepared(&fixture).await;
    let base = head(repository.as_path()).await;
    let big = "line of text\n".repeat(200);
    tokio::fs::write(worktree.as_path().join("README"), &big)
        .await
        .expect("edit");
    let limits = DiffLimits::new(16, 256).expect("limits");
    let request = InspectRequest::new(worktree, DiffRequest::AgainstBase { base, limits });
    let mut sink = VecSink::default();
    let inspection = workspace()
        .inspect(&request, &mut sink, &control())
        .await
        .expect("inspect");
    let DiffOutput::Sunk {
        bytes,
        preview,
        truncated,
    } = inspection.diff()
    else {
        panic!("large diff goes to the sink");
    };
    assert_eq!(*bytes, 256);
    assert!(*truncated);
    assert_eq!(sink.0.len(), 256);
    assert_eq!(preview.len(), 16);
    assert!(sink.0.starts_with(preview.as_bytes()));
}

#[tokio::test]
async fn commit_stages_everything_and_reports_nothing_to_commit() {
    let fixture = Fixture::new().await;
    let (repository, worktree) = prepared(&fixture).await;
    let base = head(repository.as_path()).await;
    let outcome = commit(&worktree, "added", b"x").await;
    let CommitOutcome::Committed(revision) = &outcome else {
        panic!("a change is committed");
    };
    assert_ne!(revision, &base);
    assert_eq!(&head(worktree.as_path()).await, revision);
    let message = CommitMessage::new("empty").expect("message");
    let unchanged = workspace()
        .commit(&worktree, &message, &control())
        .await
        .expect("noop");
    assert_eq!(unchanged, CommitOutcome::NothingToCommit(revision.clone()));
}

#[tokio::test]
async fn apply_fast_forwards_checked_out_target_and_is_idempotent() {
    let fixture = Fixture::new().await;
    let (repository, worktree) = prepared(&fixture).await;
    let from = head(repository.as_path()).await;
    let revision = commit(&worktree, "README", b"applied\n")
        .await
        .head()
        .clone();
    let main = BranchName::new("main").expect("main");
    let request = ApplyRequest::new(repository.clone(), main, revision.clone());
    let applied = workspace()
        .apply(&request, &control())
        .await
        .expect("apply");
    assert_eq!(
        applied,
        ApplyOutcome::FastForwarded {
            from,
            to: revision.clone()
        }
    );
    let readme = tokio::fs::read(repository.as_path().join("README"))
        .await
        .expect("readme");
    assert_eq!(readme, b"applied\n", "checkout is updated");
    let again = workspace()
        .apply(&request, &control())
        .await
        .expect("again");
    assert_eq!(again, ApplyOutcome::AlreadyApplied { head: revision });
}

#[tokio::test]
async fn apply_moves_branch_that_is_not_checked_out() {
    let fixture = Fixture::new().await;
    let (repository, worktree) = prepared(&fixture).await;
    git(repository.as_path(), &["branch", "release"]).await;
    let revision = commit(&worktree, "file", b"x").await.head().clone();
    let release = BranchName::new("release").expect("release");
    let request = ApplyRequest::new(repository.clone(), release, revision.clone());
    workspace()
        .apply(&request, &control())
        .await
        .expect("apply");
    assert_eq!(
        git(repository.as_path(), &["rev-parse", "release"]).await,
        revision.as_str()
    );
}

#[tokio::test]
async fn apply_rejects_dirty_checkout_diverged_target_and_missing_branch() {
    let fixture = Fixture::new().await;
    let (repository, worktree) = prepared(&fixture).await;
    let revision = commit(&worktree, "file", b"x").await.head().clone();
    let main = BranchName::new("main").expect("main");
    tokio::fs::write(repository.as_path().join("README"), b"dirty\n")
        .await
        .expect("dirty");
    let request = ApplyRequest::new(repository.clone(), main.clone(), revision.clone());
    let error = workspace()
        .apply(&request, &control())
        .await
        .expect_err("dirty");
    assert_eq!(error.kind(), ErrorKind::Dirty);
    git(repository.as_path(), &["commit", "-qam", "diverge"]).await;
    let error = workspace()
        .apply(&request, &control())
        .await
        .expect_err("diverged");
    assert_eq!(error.kind(), ErrorKind::NotFastForward);
    let missing = BranchName::new("missing").expect("branch");
    let request = ApplyRequest::new(repository, missing, revision);
    let error = workspace()
        .apply(&request, &control())
        .await
        .expect_err("missing");
    assert_eq!(error.kind(), ErrorKind::NotFound);
}

#[tokio::test]
async fn revision_resolves_head_and_branch_and_reports_missing() {
    let fixture = Fixture::new().await;
    let (repository, worktree) = prepared(&fixture).await;
    let expected = head(repository.as_path()).await;
    let target = RevisionTarget::WorktreeHead(worktree);
    assert_eq!(
        workspace()
            .revision(&target, &control())
            .await
            .expect("head"),
        expected
    );
    let branch = RevisionTarget::Branch {
        repository: repository.clone(),
        branch: BranchName::new("main").expect("main"),
    };
    assert_eq!(
        workspace()
            .revision(&branch, &control())
            .await
            .expect("main"),
        expected
    );
    let missing = RevisionTarget::Branch {
        repository,
        branch: BranchName::new("nope").expect("nope"),
    };
    let error = workspace()
        .revision(&missing, &control())
        .await
        .expect_err("missing");
    assert_eq!(error.kind(), ErrorKind::NotFound);
    let gone =
        RevisionTarget::WorktreeHead(WorktreePath::new(fixture.base.join("gone")).expect("path"));
    let error = workspace()
        .revision(&gone, &control())
        .await
        .expect_err("gone");
    assert_eq!(error.kind(), ErrorKind::NotFound);
}
