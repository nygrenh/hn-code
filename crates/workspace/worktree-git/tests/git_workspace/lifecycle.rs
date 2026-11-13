//! Probe, prepare and remove.
use crate::support::{Fixture, branch, control, git, head, prepare_request, workspace};
use worktree::{
    ErrorKind, PrepareOutcome, PrepareRequest, RemoveRequest, RepositoryPath, Revision, Workspace,
};

#[tokio::test]
async fn probe_accepts_top_level_and_rejects_non_repositories() {
    let fixture = Fixture::new().await;
    let repository = fixture.repository().await;
    let info = workspace()
        .probe(&repository, &control())
        .await
        .expect("probe repository");
    assert_eq!(info.toplevel(), &repository);
    assert_eq!(info.head_branch().map(|b| b.as_str()), Some("main"));
    assert_eq!(info.head(), Some(&head(repository.as_path()).await));

    let plain = fixture.base.join("sessions");
    let subdirectory = repository.as_path().join("sub");
    tokio::fs::create_dir(&subdirectory).await.expect("subdir");
    for path in [plain, subdirectory, fixture.base.join("missing")] {
        let error = workspace()
            .probe(&RepositoryPath::new(&path).expect("path"), &control())
            .await
            .expect_err("not a repository top level");
        assert_eq!(error.kind(), ErrorKind::NotARepository, "{path:?}");
    }
}

#[tokio::test]
async fn prepare_creates_then_is_idempotent_on_existing_worktree() {
    let fixture = Fixture::new().await;
    let repository = fixture.repository().await;
    let request = prepare_request(&fixture, &repository).await;
    let created = workspace()
        .prepare(&request, &control())
        .await
        .expect("create");
    assert_eq!(created.outcome(), PrepareOutcome::Created);
    assert_eq!(created.head(), request.base());
    let again = workspace()
        .prepare(&request, &control())
        .await
        .expect("again");
    assert_eq!(again.outcome(), PrepareOutcome::Existing);
    assert_eq!(again.head(), created.head());
    let current = git(
        fixture.worktree().as_path(),
        &["symbolic-ref", "--short", "HEAD"],
    )
    .await;
    assert_eq!(current, branch().as_str());
}

#[tokio::test]
async fn prepare_reattaches_branch_after_worktree_dir_vanished() {
    let fixture = Fixture::new().await;
    let repository = fixture.repository().await;
    let request = prepare_request(&fixture, &repository).await;
    workspace()
        .prepare(&request, &control())
        .await
        .expect("create");
    let path = fixture.worktree();
    tokio::fs::write(path.as_path().join("work"), b"kept")
        .await
        .expect("write");
    git(path.as_path(), &["add", "work"]).await;
    git(path.as_path(), &["commit", "-qm", "work"]).await;
    let committed = head(path.as_path()).await;
    tokio::fs::remove_dir_all(path.as_path())
        .await
        .expect("vanish");
    let reattached = workspace()
        .prepare(&request, &control())
        .await
        .expect("reattach");
    assert_eq!(reattached.outcome(), PrepareOutcome::Reattached);
    assert_eq!(reattached.head(), &committed, "branch commits are kept");
}

#[tokio::test]
async fn prepare_recovers_half_created_locked_worktree() {
    let fixture = Fixture::new().await;
    let repository = fixture.repository().await;
    let request = prepare_request(&fixture, &repository).await;
    workspace()
        .prepare(&request, &control())
        .await
        .expect("create");
    let path = fixture.worktree();
    let path_text = path.as_path().to_str().expect("utf-8 path");
    git(
        repository.as_path(),
        &["worktree", "lock", "--reason", "initializing", path_text],
    )
    .await;
    let recovered = workspace()
        .prepare(&request, &control())
        .await
        .expect("recover");
    assert_eq!(recovered.outcome(), PrepareOutcome::Reattached);
}

#[tokio::test]
async fn prepare_rejects_occupied_path_but_clears_empty_dir() {
    let fixture = Fixture::new().await;
    let repository = fixture.repository().await;
    let request = prepare_request(&fixture, &repository).await;
    let path = fixture.worktree();
    tokio::fs::create_dir(path.as_path()).await.expect("dir");
    tokio::fs::write(path.as_path().join("stray"), b"x")
        .await
        .expect("stray");
    let error = workspace()
        .prepare(&request, &control())
        .await
        .expect_err("occupied");
    assert_eq!(error.kind(), ErrorKind::Collision);
    assert!(path.as_path().join("stray").exists(), "nothing is touched");
    tokio::fs::remove_file(path.as_path().join("stray"))
        .await
        .expect("unstray");
    let created = workspace()
        .prepare(&request, &control())
        .await
        .expect("empty dir ok");
    assert_eq!(created.outcome(), PrepareOutcome::Created);
}

#[tokio::test]
async fn prepare_rejects_non_repository_and_missing_base() {
    let fixture = Fixture::new().await;
    let repository = fixture.repository().await;
    let plain = fixture.base.join("plain");
    tokio::fs::create_dir(&plain).await.expect("plain dir");
    let not_repo = RepositoryPath::new(plain).expect("path");
    let base = head(repository.as_path()).await;
    let request =
        PrepareRequest::new(not_repo, fixture.worktree(), branch(), base).expect("request");
    let error = workspace()
        .prepare(&request, &control())
        .await
        .expect_err("non-repo");
    assert_eq!(error.kind(), ErrorKind::NotARepository);

    let missing = Revision::new("0".repeat(40)).expect("revision");
    let request =
        PrepareRequest::new(repository, fixture.worktree(), branch(), missing).expect("request");
    let error = workspace()
        .prepare(&request, &control())
        .await
        .expect_err("no base");
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert!(!fixture.worktree().as_path().exists());
}

#[tokio::test]
async fn remove_deletes_dirty_worktree_and_branch_then_is_idempotent() {
    let fixture = Fixture::new().await;
    let repository = fixture.repository().await;
    let request = prepare_request(&fixture, &repository).await;
    workspace()
        .prepare(&request, &control())
        .await
        .expect("create");
    let path = fixture.worktree();
    tokio::fs::write(path.as_path().join("dirty"), b"x")
        .await
        .expect("dirty");
    let remove = RemoveRequest::new(repository.clone(), path.clone(), branch());
    let removed = workspace()
        .remove(&remove, &control())
        .await
        .expect("remove");
    assert!(removed.worktree_removed && removed.branch_deleted);
    assert!(!path.as_path().exists());
    let branches = git(
        repository.as_path(),
        &["branch", "--list", branch().as_str()],
    )
    .await;
    assert!(branches.is_empty());
    let again = workspace()
        .remove(&remove, &control())
        .await
        .expect("missing is ok");
    assert!(!again.worktree_removed && !again.branch_deleted);
}

#[tokio::test]
async fn remove_handles_vanished_worktree_dir() {
    let fixture = Fixture::new().await;
    let repository = fixture.repository().await;
    let request = prepare_request(&fixture, &repository).await;
    workspace()
        .prepare(&request, &control())
        .await
        .expect("create");
    tokio::fs::remove_dir_all(fixture.worktree().as_path())
        .await
        .expect("vanish");
    let remove = RemoveRequest::new(repository.clone(), fixture.worktree(), branch());
    let removed = workspace()
        .remove(&remove, &control())
        .await
        .expect("remove");
    assert!(removed.branch_deleted);
    let list = git(repository.as_path(), &["worktree", "list", "--porcelain"]).await;
    assert!(
        !list.contains("sessions/s/worktree"),
        "stale metadata pruned"
    );
}
