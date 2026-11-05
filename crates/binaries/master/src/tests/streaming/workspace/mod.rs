use crate::prelude::*;

use super::super::*;
use crate::streaming::{ExecutionRuntime, WorkspaceName};
use exec::{Cancellation, CommandRequest};
use std::path::PathBuf;

struct WorkspaceFixture {
    root: PathBuf,
    runtime: Arc<ExecutionRuntime>,
}
impl Drop for WorkspaceFixture {
    fn drop(&mut self) {
        let _cleanup = std::fs::remove_dir_all(&self.root);
    }
}
impl WorkspaceFixture {
    async fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "tau-retained-workspace-{}",
            id_base::Id::new_v4().unwrap()
        ));
        let repository = root.join("repository");
        ::tokio::fs::create_dir_all(&repository).await.unwrap();
        git_fixture(&repository, &["init", "-b", "main"]).await;
        git_fixture(
            &repository,
            &["config", "user.email", "tau@example.invalid"],
        )
        .await;
        git_fixture(&repository, &["config", "user.name", "Tau Test"]).await;
        ::tokio::fs::write(repository.join("README"), "fixture\n")
            .await
            .unwrap();
        git_fixture(&repository, &["add", "README"]).await;
        git_fixture(&repository, &["commit", "-m", "fixture"]).await;
        let service = open_master("sqlite::memory:").await.unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(ToolCallingProvider::default()))
            .unwrap()
            .with_local_execution(
                "main",
                repository,
                root.join("worktrees"),
                root.join("blobs"),
                2,
            )
            .unwrap();
        Self {
            root,
            runtime: endpoint.execution.unwrap(),
        }
    }
    async fn run(&self, session: id_base::Id, command: &str) -> exec::CommandResult {
        self.runtime
            .execute_session_command(
                session,
                CommandRequest::new(
                    "/bin/sh",
                    vec!["-c".into(), command.into()],
                    Duration::from_secs(3),
                    64 * 1024,
                )
                .unwrap(),
                Cancellation::default(),
            )
            .await
            .unwrap()
    }
    fn path(&self, session: id_base::Id) -> PathBuf {
        self.root
            .join("worktrees/main")
            .join(format!("session-{session}"))
    }
}

#[::tokio::test]
async fn coding_workspace_persists_across_calls_and_runtime_restart_and_isolates_sessions() {
    let fixture = WorkspaceFixture::new().await;
    let session = id_base::Id::new_v4().unwrap();
    let other = id_base::Id::new_v4().unwrap();
    fixture.run(session, "echo saved > saved.txt").await;
    assert_eq!(
        fixture.run(session, "cat saved.txt").await.stdout(),
        b"saved\n"
    );
    assert_eq!(
        fixture.run(other, "test ! -e saved.txt").await.status(),
        exec::CommandStatus::Exited { code: Some(0) }
    );
    let replacement = ExecutionRuntime {
        executor: exec_local::LocalExecutor::new(2).unwrap(),
        worktrees: worktree_git::GitWorktreeManager::default(),
        blobs: blobs_fs::FileBlobStore::new(fixture.root.join("blobs")).unwrap(),
        repository: fixture.root.join("repository"),
        worktree_root: fixture.root.join("worktrees"),
        workspace: WorkspaceName::try_new("main".into()).unwrap(),
        active_execution_cancellations: Default::default(),
        workspace_locks: Default::default(),
        apply_lock: Default::default(),
        task_owner: fixture.runtime.task_owner.clone(),
    };
    let inspection = replacement.inspect_workspace(session).await.unwrap();
    assert!(inspection.status.contains("saved.txt"));
    assert_eq!(
        replacement
            .read_workspace_artifact(session, "saved.txt".into())
            .await
            .unwrap(),
        "saved\n"
    );
    assert!(
        replacement
            .read_workspace_artifact(session, "@output".into())
            .await
            .unwrap()
            .contains("saved")
    );
    replacement
        .cleanup_workspace(session)
        .await
        .expect_err("workspace operation must reject invalid state");
    assert!(fixture.path(session).join("saved.txt").exists());
    replacement.cleanup_workspace(other).await.unwrap();
    assert!(!fixture.path(other).exists());
    replacement
        .prepare_workspace(other)
        .await
        .expect_err("workspace operation must reject invalid state");
}

#[::tokio::test]
async fn coding_workspace_commit_apply_retries_preserve_dirty_repository() {
    let fixture = WorkspaceFixture::new().await;
    let session = id_base::Id::new_v4().unwrap();
    fixture
        .run(session, "echo changed > README; echo new > new.txt")
        .await;
    let commit_request = id_base::Id::new_v4().unwrap();
    let revision = fixture
        .runtime
        .commit_workspace(session, commit_request, "record coding result".into())
        .await
        .unwrap();
    assert_eq!(
        fixture
            .runtime
            .commit_workspace(session, commit_request, "record coding result".into())
            .await
            .unwrap(),
        revision
    );
    fixture
        .runtime
        .commit_workspace(session, commit_request, "different request".into())
        .await
        .expect_err("workspace operation must reject invalid state");
    fixture
        .runtime
        .cleanup_workspace(session)
        .await
        .expect_err("workspace operation must reject invalid state");
    ::tokio::fs::write(fixture.root.join("repository/README"), "user changes\n")
        .await
        .unwrap();
    let apply_request = id_base::Id::new_v4().unwrap();
    fixture
        .runtime
        .apply_workspace(session, apply_request)
        .await
        .expect_err("workspace operation must reject invalid state");
    assert_eq!(
        ::tokio::fs::read_to_string(fixture.root.join("repository/README"))
            .await
            .unwrap(),
        "user changes\n"
    );
    ::tokio::fs::write(fixture.root.join("repository/README"), "fixture\n")
        .await
        .unwrap();
    assert_eq!(
        fixture
            .runtime
            .apply_workspace(session, apply_request)
            .await
            .unwrap(),
        revision
    );
    assert_eq!(
        fixture
            .runtime
            .apply_workspace(session, apply_request)
            .await
            .unwrap(),
        revision
    );
    assert_eq!(
        ::tokio::fs::read_to_string(fixture.root.join("repository/new.txt"))
            .await
            .unwrap(),
        "new\n"
    );
    assert!(fixture.path(session).exists());
    fixture.runtime.cleanup_workspace(session).await.unwrap();
    assert!(!fixture.path(session).exists());
}

#[::tokio::test]
async fn coding_workspace_rejects_artifact_escape_and_corrupt_metadata() {
    use std::os::unix::fs::symlink;
    let fixture = WorkspaceFixture::new().await;
    let session = id_base::Id::new_v4().unwrap();
    fixture.run(session, "echo saved > saved.txt").await;
    for path in [
        "../repository/README",
        "/etc/passwd",
        ".git",
        "saved.txt/../README",
    ] {
        assert!(
            fixture
                .runtime
                .read_workspace_artifact(session, path.into())
                .await
                .is_err(),
            "{path}"
        );
    }
    symlink(
        fixture.root.join("repository/README"),
        fixture.path(session).join("escape"),
    )
    .unwrap();
    fixture
        .runtime
        .read_workspace_artifact(session, "escape".into())
        .await
        .expect_err("workspace operation must reject invalid state");
    ::tokio::fs::write(
        fixture
            .root
            .join("worktrees/main")
            .join(format!("session-{session}.json")),
        b"{}",
    )
    .await
    .unwrap();
    fixture
        .runtime
        .inspect_workspace(session)
        .await
        .expect_err("workspace operation must reject invalid state");
    assert!(fixture.path(session).join("saved.txt").exists());
}

#[::tokio::test]
async fn coding_workspace_recovers_uncertain_commit_and_preserves_hook_failure() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = WorkspaceFixture::new().await;
    let session = id_base::Id::new_v4().unwrap();
    fixture.run(session, "echo changed > README").await;
    let request = id_base::Id::new_v4().unwrap();
    let revision = fixture
        .runtime
        .commit_workspace(session, request, "durable operation".into())
        .await
        .unwrap();
    let receipt_path = fixture
        .root
        .join("worktrees/main")
        .join(format!("session-{session}.actions"))
        .join(format!("{request}.json"));
    let mut receipt: json_base::serde_json::Value =
        json_base::serde_json::from_slice(&::tokio::fs::read(&receipt_path).await.unwrap())
            .unwrap();
    *receipt.get_mut("result").expect("fixture receipt result") =
        json_base::serde_json::Value::Null;
    ::tokio::fs::write(
        receipt_path,
        json_base::serde_json::to_vec(&receipt).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        fixture
            .runtime
            .commit_workspace(session, request, "durable operation".into())
            .await
            .unwrap(),
        revision
    );
    let hooks = fixture.root.join("hooks");
    ::tokio::fs::create_dir_all(&hooks).await.unwrap();
    let hook = hooks.join("pre-commit");
    ::tokio::fs::write(&hook, "#!/bin/sh\nexit 1\n")
        .await
        .unwrap();
    ::tokio::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o700))
        .await
        .unwrap();
    git_fixture(
        &fixture.root.join("repository"),
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    )
    .await;
    fixture.run(session, "echo retained > failed.txt").await;
    fixture
        .runtime
        .commit_workspace(
            session,
            id_base::Id::new_v4().unwrap(),
            "must obey hooks".into(),
        )
        .await
        .expect_err("workspace operation must reject invalid state");
    assert_eq!(
        ::tokio::fs::read_to_string(fixture.path(session).join("failed.txt"))
            .await
            .unwrap(),
        "retained\n"
    );
    assert_eq!(
        fixture
            .runtime
            .inspect_workspace(session)
            .await
            .unwrap()
            .head_revision,
        revision
    );
}

#[::tokio::test]
async fn coding_workspace_bounds_artifacts_and_preserves_ignored_files_on_cleanup() {
    let fixture = WorkspaceFixture::new().await;
    let session = id_base::Id::new_v4().unwrap();
    fixture
        .run(
            session,
            "echo ignored > .gitignore; echo preserved > ignored; head -c 33000 /dev/zero > large",
        )
        .await;
    fixture
        .runtime
        .read_workspace_artifact(session, "large".into())
        .await
        .expect_err("workspace operation must reject invalid state");
    ::tokio::fs::remove_file(fixture.path(session).join("large"))
        .await
        .unwrap();
    // Ignore through local Git configuration without changing tracked files.
    let excludes = fixture.root.join("excludes");
    ::tokio::fs::write(&excludes, "ignored\n").await.unwrap();
    ::tokio::fs::remove_file(fixture.path(session).join(".gitignore"))
        .await
        .unwrap();
    git_fixture(
        &fixture.path(session),
        &["config", "core.excludesFile", excludes.to_str().unwrap()],
    )
    .await;
    fixture
        .runtime
        .cleanup_workspace(session)
        .await
        .expect_err("workspace operation must reject invalid state");
    assert_eq!(
        ::tokio::fs::read_to_string(fixture.path(session).join("ignored"))
            .await
            .unwrap(),
        "preserved\n"
    );
}

#[::tokio::test]
async fn coding_workspace_rejects_concurrent_master_and_recovers_partial_creation() {
    let fixture = WorkspaceFixture::new().await;
    let session = id_base::Id::new_v4().unwrap();
    fixture.runtime.prepare_workspace(session).await.unwrap();
    let other = ExecutionRuntime {
        executor: exec_local::LocalExecutor::new(1).unwrap(),
        worktrees: worktree_git::GitWorktreeManager::default(),
        blobs: blobs_fs::FileBlobStore::new(fixture.root.join("blobs")).unwrap(),
        repository: fixture.root.join("repository"),
        worktree_root: fixture.root.join("worktrees"),
        workspace: WorkspaceName::try_new("main".into()).unwrap(),
        active_execution_cancellations: Default::default(),
        workspace_locks: Default::default(),
        apply_lock: Default::default(),
        task_owner: fixture.runtime.task_owner.clone(),
    };
    let runtime = Arc::clone(&fixture.runtime);
    let task = ::tokio::spawn(async move {
        runtime
            .execute_session_command(
                session,
                CommandRequest::new(
                    "/bin/sh",
                    vec!["-c".into(), "echo busy > busy; sleep 0.2".into()],
                    Duration::from_secs(3),
                    4096,
                )
                .unwrap(),
                Cancellation::default(),
            )
            .await
    });
    let entered = ::tokio::time::timeout(Duration::from_secs(2), async {
        while !fixture.path(session).join("busy").exists() {
            ::tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    if entered.is_err() {
        task.abort();
        let _drained = task.await;
        panic!("workspace command did not start within deadline");
    }
    other
        .inspect_workspace(session)
        .await
        .expect_err("workspace operation must reject invalid state");
    join_fixture(task, fixture_deadline())
        .await
        .unwrap()
        .unwrap();
    ::tokio::fs::remove_file(fixture.path(session).join("busy"))
        .await
        .unwrap();
    git_fixture(
        &fixture.root.join("repository"),
        &[
            "worktree",
            "remove",
            fixture.path(session).to_str().unwrap(),
        ],
    )
    .await;
    other.prepare_workspace(session).await.unwrap();
    assert_eq!(
        other
            .read_workspace_artifact(session, "README".into())
            .await
            .unwrap(),
        "fixture\n"
    );
}

#[::tokio::test]
async fn coding_workspace_cancellation_preserves_files_and_does_not_cancel_other_sessions() {
    let fixture = WorkspaceFixture::new().await;
    let session = id_base::Id::new_v4().unwrap();
    let other_session = id_base::Id::new_v4().unwrap();
    let cancellation = Cancellation::default();
    let other_cancellation = Cancellation::default();
    let _active = fixture
        .runtime
        .install_execution_cancellation(format!("tool/{session}/call_0"), cancellation.clone())
        .unwrap();
    let _other = fixture
        .runtime
        .install_execution_cancellation(
            format!("tool/{other_session}/call_0"),
            other_cancellation.clone(),
        )
        .unwrap();
    let command = CommandRequest::new(
        "/bin/sh",
        vec!["-c".into(), "echo retained > saved; sleep 30".into()],
        Duration::from_secs(3),
        4096,
    )
    .unwrap();
    let (result, started) = ::tokio::join!(
        fixture
            .runtime
            .execute_session_command(session, command, cancellation.clone()),
        async {
            let entered = ::tokio::time::timeout(Duration::from_secs(2), async {
                while !fixture.path(session).join("saved").exists() {
                    ::tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await;
            assert!(fixture.runtime.cancel_session_execution(session).unwrap());
            entered
        }
    );
    started.unwrap();
    assert_eq!(result.unwrap().status(), exec::CommandStatus::Cancelled);
    assert!(!other_cancellation.is_cancelled());
    assert_eq!(
        fixture
            .runtime
            .read_workspace_artifact(session, "saved".into())
            .await
            .unwrap(),
        "retained\n"
    );
    fixture
        .runtime
        .cleanup_workspace(session)
        .await
        .expect_err("workspace operation must reject invalid state");
}

#[::tokio::test]
async fn coding_workspace_keeps_requested_initial_revision_and_rejects_revision_conflicts() {
    let fixture = WorkspaceFixture::new().await;
    let original = fixture
        .runtime
        .worktrees
        .current_revision(
            &fixture.root.join("repository"),
            worktree::OperationControl::new(Duration::from_secs(2)).unwrap(),
        )
        .await
        .unwrap();
    ::tokio::fs::write(fixture.root.join("repository/README"), "new base\n")
        .await
        .unwrap();
    git_fixture(&fixture.root.join("repository"), &["add", "README"]).await;
    git_fixture(
        &fixture.root.join("repository"),
        &["commit", "-m", "advance origin"],
    )
    .await;
    let session = id_base::Id::new_v4().unwrap();
    fixture
        .runtime
        .validate_session_revision(session, "HEAD~1")
        .await
        .unwrap();
    assert_eq!(
        fixture
            .runtime
            .inspect_workspace(session)
            .await
            .unwrap()
            .base_revision,
        original
    );
    assert_eq!(
        fixture
            .runtime
            .read_workspace_artifact(session, "README".into())
            .await
            .unwrap(),
        "fixture\n"
    );
    fixture
        .runtime
        .validate_session_revision(session, "HEAD")
        .await
        .expect_err("workspace operation must reject invalid state");
    let invalid_session = id_base::Id::new_v4().unwrap();
    fixture
        .runtime
        .validate_session_revision(invalid_session, "--help")
        .await
        .expect_err("workspace operation must reject invalid state");
    assert!(!fixture.path(invalid_session).exists());
}

#[::tokio::test]
async fn coding_workspace_bounds_large_diff_and_artifact_wire_expansion() {
    let fixture = WorkspaceFixture::new().await;
    let session = id_base::Id::new_v4().unwrap();
    fixture.runtime.prepare_workspace(session).await.unwrap();
    assert!(
        fixture
            .runtime
            .latest_workspace_output(session)
            .await
            .unwrap()
            .is_none()
    );
    ::tokio::fs::write(
        fixture.path(session).join("README"),
        "changed\n".repeat(16000),
    )
    .await
    .unwrap();
    let inspection = fixture.runtime.inspect_workspace(session).await.unwrap();
    assert!(inspection.truncated);
    assert!(inspection.diff.len() <= 16 * 1024);
    ::tokio::fs::write(fixture.path(session).join("controls"), vec![1_u8; 16000])
        .await
        .unwrap();
    let content = fixture
        .runtime
        .read_workspace_artifact(session, "controls".into())
        .await
        .unwrap();
    assert!(content.contains("artifact truncated"));
    let frame = Frame::new(Message::WorkspaceArtifact(protocol::WorkspaceArtifact {
        request_id: id_base::Id::new_v4().unwrap(),
        session_id: session,
        path: "controls".into(),
        content,
    }));
    crate::wire::encode_outbound_frame(&codec_json::JsonCodec::default(), &frame).unwrap();
}
