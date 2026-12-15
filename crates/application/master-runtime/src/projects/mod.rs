//! The project registry (S3-1 §2.12): register a local git repository, update, archive,
//! unarchive and list projects.
use crate::prelude::*;

use std::{
    fs,
    path::{Path, PathBuf},
};

use catalog::{
    Actor, CatalogEntity, IdempotencyClaim, IdempotencyOutcome, IdempotentWrite, Project,
    ProjectName, RepoPath, Revision,
};
use id_base::{IdempotencyKey, ProjectId};

use crate::{
    CommandOutcome, RegisterProject, UpdateProject,
    digest::{CommandIdentity, reference},
    ids,
    shared::Shared,
    startup::now,
};

mod problem;

pub use problem::RepoPathProblem;

const KIND: &str = "register_project";
/// What the repository probe found.
struct Repository {
    path: RepoPath,
    dir_name: Option<String>,
}

/// Replaces a leading `~/` with this process's home folder; other paths are returned as is.
///
/// Reads the environment; blocks only on a user database lookup when `HOME` is unset.
pub fn expand_home(path: PathBuf) -> PathBuf {
    expand_from(path, std::env::home_dir())
}

fn expand_from(path: PathBuf, home: Option<PathBuf>) -> PathBuf {
    // `strip_prefix` matches whole components, so `~user` is left alone.
    match (path.strip_prefix("~"), home) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => path,
    }
}

/// Registers a repository, or replays an earlier registration with the same key.
pub(crate) async fn register_project(
    shared: &Shared,
    command: RegisterProject,
    by: Actor,
    key: IdempotencyKey,
) -> Result<CommandOutcome<Project>, Error> {
    if !command.repo_path.is_absolute() {
        return Err(master_runtime_err!(
            Invalid { field: "repo_path" },
            "repository path is not absolute"
        ));
    }
    let path = command.repo_path.clone();
    let data_dir = shared.dir.root().to_path_buf();
    let repository = shared
        .blocking("probe-repository", move || probe(&path, &data_dir))
        .await?;
    let identity = CommandIdentity::new(KIND)?
        .field(repository.path.as_str().as_bytes())
        .optional(command.name.as_ref().map(|name| name.as_str().as_bytes()));
    let reference = reference(by, shared.master_id, key);
    if let Some(record) = shared
        .call(
            shared.store().idempotency_lookup(reference),
            "idempotency read failed",
        )
        .await?
    {
        let (kind, digest) = identity.finish();
        let outcome = record
            .replay(&kind, &digest)
            .map_err(|source| Error::catalog(source, "registration replay refused"))?;
        let project_id = ProjectId::try_from(outcome.as_bytes())
            .map_err(|source| master_runtime_err!(Internal, "stored outcome is invalid", source))?;
        let project = shared
            .call(
                shared.store().get_project(project_id),
                "project read failed",
            )
            .await?;
        return Ok(CommandOutcome {
            value: project,
            replayed: true,
        });
    }
    if shared
        .call(
            shared
                .store()
                .find_project_by_repo_path(repository.path.clone()),
            "project lookup failed",
        )
        .await?
        .is_some()
    {
        return Err(conflict("repo_path", "repository is already registered"));
    }
    let name = match command.name {
        Some(name) => name,
        None => ProjectName::try_from(repository.dir_name.unwrap_or_else(|| "project".to_owned()))
            .map_err(|source| Error::catalog(source, "invalid project name"))?,
    };
    let project_id = ids::mint(ProjectId::random)?;
    let at = now()?;
    let claim = identity.claim(reference, at);
    let register = catalog::RegisterProject {
        project_id,
        name,
        repo_path: repository.path,
        by,
        at,
    };
    let write = write(claim, project_id)?;
    let project = shared
        .call(
            shared.store().register_project(register, write),
            "project not registered",
        )
        .await?;
    shared.feeds.bump();
    Ok(CommandOutcome {
        value: project,
        replayed: false,
    })
}

/// Renames a project under its expected revision.
pub(crate) async fn update_project(
    shared: &Shared,
    command: UpdateProject,
    by: Actor,
    key: IdempotencyKey,
) -> Result<CommandOutcome<Project>, Error> {
    let identity = CommandIdentity::new("update_project")?
        .field(command.project_id.as_bytes())
        .field(&command.expected_revision.get().to_be_bytes())
        .optional(command.name.as_ref().map(|name| name.as_str().as_bytes()));
    let reference = reference(by, shared.master_id, key);
    if let Some(replayed) = replay(shared, &identity, reference, command.project_id).await? {
        return Ok(replayed);
    }
    let at = now()?;
    let update = catalog::UpdateProject {
        project_id: command.project_id,
        expected_revision: command.expected_revision,
        name: command.name,
        at,
    };
    let write = write(identity.claim(reference, at), command.project_id)?;
    match shared
        .call(
            shared.store().update_project(update, write),
            "project not updated",
        )
        .await
    {
        Ok(project) => {
            shared.feeds.bump();
            Ok(CommandOutcome {
                value: project,
                replayed: false,
            })
        }
        Err(error) if is_conflict(&error, "revision") => {
            Err(stale(shared, command.project_id, error).await)
        }
        Err(error) => Err(error),
    }
}

/// Unarchives an archived project under its expected revision.
pub(crate) async fn unarchive_project(
    shared: &Shared,
    project_id: ProjectId,
    expected_revision: Revision,
    by: Actor,
    key: IdempotencyKey,
) -> Result<CommandOutcome<Project>, Error> {
    let identity = CommandIdentity::new("unarchive_project")?
        .field(project_id.as_bytes())
        .field(&expected_revision.get().to_be_bytes());
    let reference = reference(by, shared.master_id, key);
    if let Some(replayed) = replay(shared, &identity, reference, project_id).await? {
        return Ok(replayed);
    }
    let at = now()?;
    let unarchive = catalog::UnarchiveProject {
        project_id,
        expected_revision,
        at,
    };
    let write = write(identity.claim(reference, at), project_id)?;
    match shared
        .call(
            shared.store().unarchive_project(unarchive, write),
            "project not unarchived",
        )
        .await
    {
        Ok(project) => {
            shared.feeds.bump();
            Ok(CommandOutcome {
                value: project,
                replayed: false,
            })
        }
        Err(error) if is_conflict(&error, "revision") => {
            Err(stale(shared, project_id, error).await)
        }
        Err(error) => Err(error),
    }
}

/// `StaleRevision` with the current revision, or the read failure.
async fn stale(shared: &Shared, project_id: ProjectId, error: Error) -> Error {
    match shared
        .call(
            shared.store().get_project(project_id),
            "project read failed",
        )
        .await
    {
        Ok(project) => master_runtime_err!(
            StaleRevision {
                current: project.revision
            },
            "project revision is stale",
            error
        ),
        Err(read) => read,
    }
}

/// Archives a project whose sessions are all archived; archiving again keeps the first.
pub(crate) async fn archive_project(
    shared: &Shared,
    project_id: ProjectId,
    by: Actor,
    key: IdempotencyKey,
) -> Result<CommandOutcome<Project>, Error> {
    let identity = CommandIdentity::new("archive_project")?.field(project_id.as_bytes());
    let reference = reference(by, shared.master_id, key);
    if let Some(replayed) = replay(shared, &identity, reference, project_id).await? {
        return Ok(replayed);
    }
    let at = now()?;
    let archive = catalog::ArchiveProject { project_id, by, at };
    let write = write(identity.claim(reference, at), project_id)?;
    let project = shared
        .call(
            shared.store().archive_project(archive, write),
            "project not archived",
        )
        .await?;
    shared.feeds.bump();
    Ok(CommandOutcome {
        value: project,
        replayed: false,
    })
}

/// The current project when `reference` already ran the same command.
async fn replay(
    shared: &Shared,
    identity: &CommandIdentity,
    reference: catalog::IdempotencyRef,
    project_id: ProjectId,
) -> Result<Option<CommandOutcome<Project>>, Error> {
    let Some(record) = shared
        .call(
            shared.store().idempotency_lookup(reference),
            "idempotency read failed",
        )
        .await?
    else {
        return Ok(None);
    };
    let (kind, digest) = identity.peek();
    record
        .replay(&kind, &digest)
        .map_err(|source| Error::catalog(source, "project replay refused"))?;
    let project = shared
        .call(
            shared.store().get_project(project_id),
            "project read failed",
        )
        .await?;
    Ok(Some(CommandOutcome {
        value: project,
        replayed: true,
    }))
}

fn write(claim: IdempotencyClaim, project_id: ProjectId) -> Result<IdempotentWrite, Error> {
    Ok(IdempotentWrite {
        claim,
        outcome: IdempotencyOutcome::try_from(project_id.as_bytes().to_vec())
            .map_err(|source| Error::catalog(source, "invalid outcome"))?,
    })
}

/// A [`ErrorKind::RepositoryPath`] error.
fn path_problem(problem: RepoPathProblem, message: &'static str) -> Error {
    master_runtime_err!(RepositoryPath { problem }, message)
}

/// Maps a filesystem failure on the offered path to what the user can fix.
fn io_problem(source: std::io::Error, message: &'static str) -> Error {
    match source.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
            master_runtime_err!(
                RepositoryPath {
                    problem: RepoPathProblem::Missing
                },
                message,
                source
            )
        }
        std::io::ErrorKind::PermissionDenied => master_runtime_err!(
            RepositoryPath {
                problem: RepoPathProblem::Denied
            },
            message,
            source
        ),
        _ => master_runtime_err!(Io, message, source),
    }
}

/// Canonicalizes `path` and checks that it is the top of a git work tree outside the data directory.
fn probe(path: &Path, data_dir: &Path) -> Result<Repository, Error> {
    let canonical = fs::canonicalize(path)
        .map_err(|source| io_problem(source, "repository path not resolved"))?;
    // Sessions write into the folder, so it must never hold hn-code's own state.
    let data_dir = fs::canonicalize(data_dir)
        .map_err(|source| master_runtime_err!(Io, "data directory not resolved", source))?;
    if canonical.starts_with(data_dir) {
        return Err(path_problem(
            RepoPathProblem::InsideDataDir,
            "repository path is inside the data directory",
        ));
    }
    if !canonical.is_dir() {
        return Err(path_problem(
            RepoPathProblem::NotFolder,
            "repository path is not a folder",
        ));
    }
    match fs::symlink_metadata(canonical.join(".git")) {
        Ok(_) => {}
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            let inside = canonical
                .ancestors()
                .skip(1)
                .any(|parent| parent.join(".git").exists());
            return Err(path_problem(
                if inside {
                    RepoPathProblem::InsideRepository
                } else {
                    RepoPathProblem::NotRepository
                },
                "path is not the top of a git repository",
            ));
        }
        Err(source) => return Err(io_problem(source, "repository metadata not readable")),
    }
    let text = canonical.to_str().ok_or_else(|| {
        master_runtime_err!(
            Invalid { field: "repo_path" },
            "repository path is not utf-8"
        )
    })?;
    let repo_path = RepoPath::try_from(text)
        .map_err(|source| Error::catalog(source, "invalid repository path"))?;
    Ok(Repository {
        path: repo_path,
        dir_name: canonical
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned),
    })
}

fn conflict(field: &'static str, message: &'static str) -> Error {
    master_runtime_err!(
        Catalog {
            kind: catalog::ErrorKind::Conflict {
                entity: CatalogEntity::Project,
                field,
            }
        },
        message
    )
}

fn is_conflict(error: &Error, on: &str) -> bool {
    matches!(
        error.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::Conflict {
                entity: CatalogEntity::Project,
                field,
            }
        } if field == on
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_own_home_prefix_is_expanded() {
        let home = || Some(PathBuf::from("/home/me"));
        let expand = |path: &str| expand_from(PathBuf::from(path), home());
        assert_eq!(expand("~/code/app"), PathBuf::from("/home/me/code/app"));
        assert_eq!(expand("~other/app"), PathBuf::from("~other/app"));
        assert_eq!(expand("/srv/~/app"), PathBuf::from("/srv/~/app"));
        assert_eq!(expand_from("~/app".into(), None), PathBuf::from("~/app"));
    }
}
