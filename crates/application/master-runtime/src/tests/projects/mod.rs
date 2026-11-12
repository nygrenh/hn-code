//! Project registration: canonical paths, non-repositories, duplicates, listing.
use crate::prelude::*;

use std::fs;

use catalog::{ArchivedFilter, CatalogEntity, PageLimit};
use tempfile::TempDir;

use super::fixtures::{Env, device, key, register, shutdown};
use crate::RegisterProject;

#[tokio::test(flavor = "multi_thread")]
async fn registering_reads_the_branch_and_lists_the_project() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    assert_eq!(project.default_branch.as_str(), "trunk");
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
    assert_eq!(error.kind(), ErrorKind::NotRepository);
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
