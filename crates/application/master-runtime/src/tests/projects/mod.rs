//! Projects: registration (canonical paths, non-repositories, duplicates, listing),
//! updates under a revision and archiving.
use crate::prelude::*;

use std::{fs, path::PathBuf};

use catalog::{
    ArchivedFilter, CatalogChange, CatalogEntity, FeedRead, PageLimit, Precondition, Project,
    ProjectName, Revision,
};
use id_base::ProjectId;
use tempfile::TempDir;

use super::fixtures::{Env, create, device, key, register, shutdown};
use crate::{MasterRuntime, RegisterProject, RepoPathProblem, UpdateProject};

#[tokio::test(flavor = "multi_thread")]
async fn registering_names_and_lists_the_project() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    assert_eq!(project.name.as_str(), "repo");
    let canonical = fs::canonicalize(&env.repo).expect("canonical");
    assert_eq!(
        project.repo_path.as_str(),
        canonical.to_str().expect("utf-8")
    );
    let limit = PageLimit::try_from(8_u16).expect("limit");
    let listed = runtime
        .list_projects(ArchivedFilter::Exclude, limit)
        .await
        .expect("list");
    assert_eq!(listed, vec![project]);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relative_path_or_a_non_repository_is_refused() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let relative = RegisterProject {
        repo_path: "relative/repo".into(),
        name: None,
    };
    let error = runtime
        .register_project(relative, device(), key())
        .await
        .expect_err("relative refused");
    assert_eq!(error.kind(), ErrorKind::Invalid { field: "repo_path" });
    let plain = TempDir::new().expect("temp dir");
    let not_repo = RegisterProject {
        repo_path: plain.path().to_path_buf(),
        name: None,
    };
    let error = runtime
        .register_project(not_repo, device(), key())
        .await
        .expect_err("non-repository refused");
    assert_eq!(error.kind(), problem(RepoPathProblem::NotRepository));
    shutdown(runtime).await;
}

fn problem(problem: RepoPathProblem) -> ErrorKind {
    ErrorKind::RepositoryPath { problem }
}

async fn refused(runtime: &MasterRuntime, path: PathBuf) -> ErrorKind {
    let command = RegisterProject {
        repo_path: path,
        name: None,
    };
    runtime
        .register_project(command, device(), key())
        .await
        .expect_err("refused")
        .kind()
}

#[tokio::test(flavor = "multi_thread")]
async fn each_unusable_path_names_its_problem() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let plain = TempDir::new().expect("temp dir");
    let missing = plain.path().join("nope");
    assert_eq!(
        refused(&runtime, missing).await,
        problem(RepoPathProblem::Missing)
    );
    let file = plain.path().join("file.txt");
    fs::write(&file, "x").expect("file");
    assert_eq!(
        refused(&runtime, file).await,
        problem(RepoPathProblem::NotFolder)
    );
    let top = plain.path().join("top");
    let sub = top.join("src");
    fs::create_dir_all(&sub).expect("sub");
    fs::create_dir_all(top.join(".git")).expect("git");
    assert_eq!(
        refused(&runtime, sub).await,
        problem(RepoPathProblem::InsideRepository)
    );
    assert_eq!(
        refused(&runtime, plain.path().to_path_buf()).await,
        problem(RepoPathProblem::NotRepository)
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_path_is_refused_and_the_same_key_replays() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let key = key();
    let command = RegisterProject {
        repo_path: env.repo.clone(),
        name: None,
    };
    let first = runtime
        .register_project(command.clone(), device(), key)
        .await
        .expect("register");
    let replay = runtime
        .register_project(command.clone(), device(), key)
        .await
        .expect("replay");
    assert!(replay.replayed);
    assert_eq!(replay.value, first.value);
    let error = runtime
        .register_project(command, device(), super::fixtures::key())
        .await
        .expect_err("duplicate refused");
    assert_eq!(
        error.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::Conflict {
                entity: CatalogEntity::Project,
                field: "repo_path"
            }
        }
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repository_inside_the_data_directory_is_refused() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    for inside in [env.data.clone(), env.data.join("sessions").join("repo")] {
        fs::create_dir_all(inside.join(".git")).expect("repo");
        let command = RegisterProject {
            repo_path: inside,
            name: None,
        };
        let error = runtime
            .register_project(command, device(), key())
            .await
            .expect_err("inside the data directory");
        assert_eq!(error.kind(), problem(RepoPathProblem::InsideDataDir));
    }
    shutdown(runtime).await;
}

fn rename(project: &Project, revision: Revision, name: &str) -> UpdateProject {
    UpdateProject {
        project_id: project.project_id,
        expected_revision: revision,
        name: Some(ProjectName::try_from(name).expect("name")),
    }
}

fn not_found() -> ErrorKind {
    ErrorKind::Catalog {
        kind: catalog::ErrorKind::NotFound {
            entity: CatalogEntity::Project,
        },
    }
}

/// The projects the session-list feed carried since `cursor`.
async fn fed_projects(runtime: &MasterRuntime, cursor: catalog::FeedCursor) -> Vec<Project> {
    let limit = PageLimit::try_from(64_u16).expect("limit");
    let FeedRead::Changes(page) = runtime
        .session_list_since(cursor, limit)
        .await
        .expect("feed")
    else {
        panic!("snapshot required");
    };
    page.items
        .into_iter()
        .filter_map(|change| match change.change {
            CatalogChange::ProjectUpsert(project) => Some(*project),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_update_renames_bumps_the_revision_feeds_and_replays() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let cursor = runtime.feed_position().await.expect("position").head();
    let key = key();
    let command = rename(&project, project.revision, "renamed");
    let updated = runtime
        .update_project(command.clone(), device(), key)
        .await
        .expect("update");
    assert!(!updated.replayed);
    assert_eq!(updated.value.name.as_str(), "renamed");
    assert_eq!(
        updated.value.revision,
        project.revision.next().expect("next")
    );
    assert_eq!(
        fed_projects(&runtime, cursor).await,
        vec![updated.value.clone()]
    );
    let replay = runtime
        .update_project(command, device(), key)
        .await
        .expect("replay");
    assert!(replay.replayed);
    assert_eq!(replay.value, updated.value);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stale_revision_is_refused_with_the_current_one_and_changes_nothing() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let current = runtime
        .update_project(rename(&project, project.revision, "first"), device(), key())
        .await
        .expect("update")
        .value;
    let error = runtime
        .update_project(
            rename(&project, project.revision, "second"),
            device(),
            key(),
        )
        .await
        .expect_err("stale");
    assert_eq!(
        error.kind(),
        ErrorKind::StaleRevision {
            current: current.revision
        }
    );
    let limit = PageLimit::try_from(8_u16).expect("limit");
    let listed = runtime
        .list_projects(ArchivedFilter::Include, limit)
        .await
        .expect("list");
    assert_eq!(listed, vec![current]);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn updating_or_archiving_an_unknown_project_is_not_found() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let mut command = rename(&project, project.revision, "ghost");
    command.project_id = ProjectId::random().expect("id");
    let error = runtime
        .update_project(command.clone(), device(), key())
        .await
        .expect_err("unknown");
    assert_eq!(error.kind(), not_found());
    let error = runtime
        .archive_project(command.project_id, device(), key())
        .await
        .expect_err("unknown");
    assert_eq!(error.kind(), not_found());
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reused_key_for_another_update_conflicts() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let key = key();
    let first = runtime
        .update_project(rename(&project, project.revision, "one"), device(), key)
        .await
        .expect("update")
        .value;
    let error = runtime
        .update_project(rename(&first, first.revision, "two"), device(), key)
        .await
        .expect_err("other command");
    assert_eq!(
        error.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::IdempotencyConflict
        }
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn archiving_waits_for_every_session_to_be_archived() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let session = create(&runtime, &project, None).await.parts().session_id;
    let error = runtime
        .archive_project(project.project_id, device(), key())
        .await
        .expect_err("active session");
    assert_eq!(
        error.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::PreconditionFailed {
                reason: Precondition::ActiveSessions { count: 1 }
            }
        }
    );
    let limit = PageLimit::try_from(8_u16).expect("limit");
    let active = runtime
        .list_projects(ArchivedFilter::Exclude, limit)
        .await
        .expect("list");
    assert_eq!(
        active,
        vec![project.clone()],
        "a refused archive changes nothing"
    );
    runtime
        .archive_session(session, device(), key())
        .await
        .expect("archive session");
    let cursor = runtime.feed_position().await.expect("position").head();
    let key = key();
    let archived = runtime
        .archive_project(project.project_id, device(), key)
        .await
        .expect("archive");
    assert!(!archived.replayed);
    assert!(archived.value.archived.is_some());
    assert_eq!(
        fed_projects(&runtime, cursor).await,
        vec![archived.value.clone()]
    );
    let replay = runtime
        .archive_project(project.project_id, device(), key)
        .await
        .expect("replay");
    assert!(replay.replayed);
    assert_eq!(replay.value, archived.value);
    let active = runtime
        .list_projects(ArchivedFilter::Exclude, limit)
        .await
        .expect("list");
    assert!(active.is_empty());
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unarchiving_reopens_feeds_and_replays() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let archived = runtime
        .archive_project(project.project_id, device(), key())
        .await
        .expect("archive")
        .value;
    let cursor = runtime.feed_position().await.expect("position").head();
    let key = key();
    let reopened = runtime
        .unarchive_project(project.project_id, archived.revision, device(), key)
        .await
        .expect("unarchive");
    assert!(!reopened.replayed);
    assert!(reopened.value.archived.is_none());
    assert_eq!(
        reopened.value.revision,
        archived.revision.next().expect("next")
    );
    assert_eq!(
        fed_projects(&runtime, cursor).await,
        vec![reopened.value.clone()]
    );
    let replay = runtime
        .unarchive_project(project.project_id, archived.revision, device(), key)
        .await
        .expect("replay");
    assert!(replay.replayed);
    assert_eq!(replay.value, reopened.value);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unarchive_refuses_open_stale_and_unknown_projects() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let error = runtime
        .unarchive_project(project.project_id, project.revision, device(), key())
        .await
        .expect_err("open");
    assert_eq!(
        error.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::PreconditionFailed {
                reason: Precondition::ProjectOpen {
                    current: project.revision
                }
            }
        }
    );
    let archived = runtime
        .archive_project(project.project_id, device(), key())
        .await
        .expect("archive")
        .value;
    let error = runtime
        .unarchive_project(project.project_id, project.revision, device(), key())
        .await
        .expect_err("stale");
    assert_eq!(
        error.kind(),
        ErrorKind::StaleRevision {
            current: archived.revision
        }
    );
    let limit = PageLimit::try_from(8_u16).expect("limit");
    let listed = runtime
        .list_projects(ArchivedFilter::Include, limit)
        .await
        .expect("list");
    assert_eq!(listed, vec![archived.clone()], "a refusal changes nothing");
    let error = runtime
        .unarchive_project(
            ProjectId::random().expect("id"),
            archived.revision,
            device(),
            key(),
        )
        .await
        .expect_err("unknown");
    assert_eq!(error.kind(), not_found());
    shutdown(runtime).await;
}
