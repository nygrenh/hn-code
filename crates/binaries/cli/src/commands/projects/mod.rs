//! `hn-code projects …`.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::ProjectId;
use client_state::view::{
    FolderProblem, IncludeArchived, Intent, IntentReply, Mutation, ProjectView, Q, ReadRequest,
};
use std::path::{Path, PathBuf};

use serde_json::json;

use super::catalog::{archived, ask};
use super::masters::registry;
use super::{connect, unexpected};
use crate::args::{ProjectArg, ProjectsAdd, ProjectsLs, ProjectsRename};
use crate::client::{Client, blocking, is_loopback, select};
use crate::config::Settings;
use crate::output;

/// # Errors
///
/// [`ErrorKind::Usage`] for a path that is not absolute on a remote master, or
/// for a local path that is missing or not a git repository, before the master
/// is contacted; connection and request failures; a repository the master
/// rejects is [`ErrorKind::Rejected`].
pub(crate) async fn add(
    settings: &Settings,
    wanted: Option<&str>,
    args: ProjectsAdd,
    json: bool,
) -> Result<Exit, Error> {
    let repo_path = repo_path(settings, wanted, &args.path).await?;
    let reply = ask(settings, wanted, |master| {
        Intent::Mutate(Mutation::RegisterProject {
            master,
            name: args.name,
            repo_path,
        })
    })
    .await?;
    print_project(reply, json, None)
}

/// # Errors
///
/// Connection and request failures.
pub(crate) async fn list(
    settings: &Settings,
    wanted: Option<&str>,
    args: ProjectsLs,
    json: bool,
) -> Result<Exit, Error> {
    let reply = ask(settings, wanted, |master| {
        Intent::Read(ReadRequest::ListProjects {
            master,
            include_archived: archived(args.archived),
        })
    })
    .await?;
    let IntentReply::Projects(projects) = reply else {
        return Err(unexpected());
    };
    if json {
        let projects: Vec<_> = projects.iter().map(output::project).collect();
        output::json_line(&json!({ "projects": projects }))?;
    } else {
        let rows: Vec<_> = projects.iter().map(output::project_text).collect();
        output::lines_or_note(
            &rows,
            "No projects yet. Add one with `hn-code projects add <name> <path>`.",
        )?;
    }
    Ok(Exit::Success)
}

/// Renames a project against the revision just read.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for an empty name or an unknown project; a concurrent edit is
/// [`ErrorKind::Conflict`]; connection and request failures.
pub(crate) async fn rename(
    settings: &Settings,
    wanted: Option<&str>,
    args: ProjectsRename,
    json: bool,
) -> Result<Exit, Error> {
    if args.name.trim().is_empty() {
        return Err(cli_err!(Usage, "the name is empty"));
    }
    let (mut client, master) = connect(settings, wanted).await?;
    let reply = match revision(&mut client, master, args.project).await {
        Ok(expected_revision) => {
            let update = Mutation::UpdateProject {
                project: Q::new(master, args.project),
                expected_revision,
                name: Some(args.name),
            };
            client.request(Intent::Mutate(update)).await
        }
        Err(error) => Err(error),
    };
    client.shutdown().await;
    print_project(reply?, json, Some("renamed"))
}

/// Unarchives a project against the revision just read.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for an unknown project; a concurrent edit, or a project that
/// is not archived, is [`ErrorKind::Conflict`]; connection and request failures.
pub(crate) async fn unarchive(
    settings: &Settings,
    wanted: Option<&str>,
    args: ProjectArg,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let reply = match revision(&mut client, master, args.project).await {
        Ok(expected_revision) => {
            let change = Mutation::UnarchiveProject {
                project: Q::new(master, args.project),
                expected_revision,
            };
            client.request(Intent::Mutate(change)).await
        }
        Err(error) => Err(error),
    };
    client.shutdown().await;
    print_project(reply?, json, Some("unarchived"))
}

/// The project's current revision, archived or not.
async fn revision(client: &mut Client, master: MasterId, project: ProjectId) -> Result<u32, Error> {
    let read = ReadRequest::ListProjects {
        master,
        include_archived: IncludeArchived::Yes,
    };
    let IntentReply::Projects(projects) = client.request(Intent::Read(read)).await? else {
        return Err(unexpected());
    };
    projects
        .iter()
        .find(|row| *row.id.id() == project)
        .map(|row| row.revision)
        .ok_or_else(|| cli_err!(Usage, "no such project on this master"))
}

/// Archives a project; the master refuses while any of its sessions is not archived.
///
/// # Errors
///
/// [`ErrorKind::Conflict`] while sessions are active, [`ErrorKind::Rejected`] for an
/// unknown project; connection and request failures.
pub(crate) async fn archive(
    settings: &Settings,
    wanted: Option<&str>,
    args: ProjectArg,
    json: bool,
) -> Result<Exit, Error> {
    let reply = ask(settings, wanted, |master| {
        Intent::Mutate(Mutation::ArchiveProject {
            project: Q::new(master, args.project),
        })
    })
    .await?;
    print_project(reply, json, Some("archived"))
}

fn print_project(reply: IntentReply, json: bool, verb: Option<&str>) -> Result<Exit, Error> {
    let IntentReply::Project(project, replayed) = reply else {
        return Err(unexpected());
    };
    if json {
        output::json_line(
            &json!({ "project": output::project(&project), "replayed": output::replayed(replayed) }),
        )?;
    } else {
        output::line(&text(&project, verb))?;
    }
    Ok(Exit::Success)
}

fn text(project: &ProjectView, verb: Option<&str>) -> String {
    match verb {
        Some(verb) => format!("{verb} {}", output::project_text(project)),
        None => output::project_text(project),
    }
}

/// The repository path to register. A local master shares this machine, so a
/// relative or `~` path is resolved here and checked; a remote path must be
/// absolute or start with `~/`, which the master expands.
async fn repo_path(settings: &Settings, wanted: Option<&str>, raw: &str) -> Result<String, Error> {
    let records = registry(settings).await?;
    let master = select(&records, wanted)?;
    let local = records
        .iter()
        .find(|record| record.master_id() == master)
        .and_then(|record| record.endpoints.first())
        .is_some_and(|endpoint| is_loopback(endpoint));
    let raw = raw.to_owned();
    if !local {
        if Path::new(&raw).is_absolute() || home_relative(&raw) {
            return Ok(raw);
        }
        return Err(cli_err!(
            Usage,
            format!("the path {raw} must be absolute: the master runs on another machine")
        ));
    }
    blocking(move || {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
        let cwd = std::env::current_dir()
            .map_err(|error| cli_err!(Usage, "the current directory is unknown", error))?;
        local_repo_path(&raw, home.as_deref().map(Path::new), &cwd)
    })
    .await
}

/// Whether `raw` starts at the home folder of the master.
pub(crate) fn home_relative(raw: &str) -> bool {
    raw.starts_with("~/") || raw.starts_with("~\\")
}

/// Resolves `raw` against `home` (`~`) and `cwd`, and checks it is a git repository.
///
/// # Errors
///
/// [`ErrorKind::Usage`] when the path does not exist, is not a directory, holds no
/// `.git`, or is inside a repository; the message says what to do.
pub(crate) fn local_repo_path(raw: &str, home: Option<&Path>, cwd: &Path) -> Result<String, Error> {
    let expanded = match (raw.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(raw),
    };
    let absolute = cwd.join(expanded);
    let refuse = |path: &Path, problem| {
        let wording = client_present::folder_problem(problem);
        cli_err!(
            Usage,
            format!(
                "{}: {}. {}",
                path.display(),
                wording.headline(client_present::Case::Lower),
                wording.detail.as_deref().unwrap_or_default()
            )
        )
    };
    let resolved = absolute
        .canonicalize()
        .map_err(|_missing| refuse(&absolute, FolderProblem::Missing))?;
    if !resolved.is_dir() {
        return Err(refuse(&resolved, FolderProblem::NotFolder));
    }
    if !resolved.join(".git").exists() {
        let inside = resolved
            .ancestors()
            .skip(1)
            .any(|parent| parent.join(".git").exists());
        return Err(refuse(
            &resolved,
            if inside {
                FolderProblem::InsideRepository
            } else {
                FolderProblem::NotRepository
            },
        ));
    }
    resolved
        .into_os_string()
        .into_string()
        .map_err(|_raw| cli_err!(Usage, "the path is not valid UTF-8"))
}
