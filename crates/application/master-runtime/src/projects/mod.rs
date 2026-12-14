//! The project registry (S3-1 §2.12): register a local git repository, update, archive,
//! unarchive and list projects.
use crate::prelude::*;

use std::{
    fs,
    path::{Path, PathBuf},
};

use catalog::{
    Actor, BranchName, CatalogEntity, IdempotencyClaim, IdempotencyOutcome, IdempotentWrite,
    Project, ProjectName, ProjectSlug, RepoPath, Revision,
};
use id_base::{IdempotencyKey, ProjectId};

use crate::{
    CommandOutcome, RegisterProject, UpdateProject,
    digest::{CommandIdentity, reference},
    ids,
    shared::Shared,
    startup::now,
};

const KIND: &str = "register_project";
const DEFAULT_BRANCH: &str = "main";
/// Further slugs tried when one is taken: `<slug>-2` to `<slug>-<n>`.
const SLUG_ATTEMPTS: u32 = 16;

/// What the repository probe found.
struct Repository {
    path: RepoPath,
    default_branch: BranchName,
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
    let repository = shared
        .blocking("probe-repository", move || probe(&path))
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
    let base = ProjectSlug::from_name(&name);
    for attempt in 1..=SLUG_ATTEMPTS {
        let slug = if attempt == 1 {
            base.clone()
        } else {
            let mut text = base.as_str().to_owned();
            text.truncate(ProjectSlug::MAX_BYTES.saturating_sub(4));
            ProjectSlug::try_from(format!("{text}-{attempt}"))
                .map_err(|source| Error::catalog(source, "invalid project slug"))?
        };
        let register = catalog::RegisterProject {
            project_id,
            name: name.clone(),
            slug,
            repo_path: repository.path.clone(),
            default_branch: repository.default_branch.clone(),
            by,
            at,
        };
        let write = write(claim.clone(), project_id)?;
        match shared
            .call(
                shared.store().register_project(register, write),
                "project not registered",
            )
            .await
        {
            Ok(project) => {
                shared.feeds.bump();
                return Ok(CommandOutcome {
                    value: project,
                    replayed: false,
                });
            }
            Err(error) if is_conflict(&error, "slug") => {}
            Err(error) => return Err(error),
        }
    }
    Err(conflict("slug", "no free project slug"))
}

/// Renames a project or changes its default branch under its expected revision.
pub(crate) async fn update_project(
    shared: &Shared,
    command: UpdateProject,
    by: Actor,
    key: IdempotencyKey,
) -> Result<CommandOutcome<Project>, Error> {
    let identity = CommandIdentity::new("update_project")?
        .field(command.project_id.as_bytes())
        .field(&command.expected_revision.get().to_be_bytes())
        .optional(command.name.as_ref().map(|name| name.as_str().as_bytes()))
        .optional(
            command
                .default_branch
                .as_ref()
                .map(|branch| branch.as_str().as_bytes()),
        );
    let reference = reference(by, shared.master_id, key);
    if let Some(replayed) = replay(shared, &identity, reference, command.project_id).await? {
        return Ok(replayed);
    }
    let at = now()?;
    let update = catalog::UpdateProject {
        project_id: command.project_id,
        expected_revision: command.expected_revision,
        name: command.name,
        default_branch: command.default_branch,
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

/// Canonicalizes `path` and checks that it is a git work tree with a `.git` entry.
/// The default branch is read from `HEAD` when it names one.
fn probe(path: &Path) -> Result<Repository, Error> {
    let canonical = fs::canonicalize(path).map_err(|source| {
        master_runtime_err!(NotRepository, "repository path does not exist", source)
    })?;
    if !canonical.is_dir() || fs::symlink_metadata(canonical.join(".git")).is_err() {
        return Err(master_runtime_err!(
            NotRepository,
            "path is not a git repository"
        ));
    }
    let text = canonical.to_str().ok_or_else(|| {
        master_runtime_err!(
            Invalid { field: "repo_path" },
            "repository path is not utf-8"
        )
    })?;
    let repo_path = RepoPath::try_from(text)
        .map_err(|source| Error::catalog(source, "invalid repository path"))?;
    let branch = head_branch(&canonical).unwrap_or_else(|| DEFAULT_BRANCH.to_owned());
    let default_branch = BranchName::try_from(branch)
        .map_err(|source| Error::catalog(source, "invalid default branch"))?;
    Ok(Repository {
        path: repo_path,
        default_branch,
        dir_name: canonical
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned),
    })
}

fn head_branch(repo: &Path) -> Option<String> {
    let git = repo.join(".git");
    let git_dir: PathBuf = if git.is_dir() {
        git
    } else {
        let pointer = fs::read_to_string(&git).ok()?;
        repo.join(pointer.trim().strip_prefix("gitdir:")?.trim())
    };
    let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .filter(|branch| !branch.is_empty())
        .map(str::to_owned)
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
