//! `tau projects …`.
use crate::prelude::*;

use client_state::view::{
    IncludeArchived, Intent, IntentReply, Mutation, ProjectView, Q, ReadRequest,
};
use serde_json::json;

use super::catalog::{archived, ask};
use super::{connect, unexpected};
use crate::args::{ProjectArg, ProjectsAdd, ProjectsLs, ProjectsRename};
use crate::config::Settings;
use crate::output;

/// # Errors
///
/// Connection and request failures; a repository the master rejects is
/// [`ErrorKind::Rejected`].
pub(crate) async fn add(
    settings: &Settings,
    wanted: Option<&str>,
    args: ProjectsAdd,
    json: bool,
) -> Result<Exit, Error> {
    let reply = ask(settings, wanted, |master| {
        Intent::Mutate(Mutation::RegisterProject {
            master,
            name: args.name,
            repo_path: args.path,
            default_branch: args.branch,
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
        for project in &projects {
            output::line(&output::project_text(project))?;
        }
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
    let read = ReadRequest::ListProjects {
        master,
        include_archived: IncludeArchived::Yes,
    };
    let reply = match client.request(Intent::Read(read)).await {
        Ok(IntentReply::Projects(projects)) => {
            match projects.iter().find(|row| *row.id.id() == args.project) {
                Some(project) => {
                    let update = Mutation::UpdateProject {
                        project: Q::new(master, args.project),
                        expected_revision: project.revision,
                        name: Some(args.name),
                        default_branch: None,
                    };
                    client.request(Intent::Mutate(update)).await
                }
                None => Err(cli_err!(Usage, "no such project on this master")),
            }
        }
        Ok(_) => Err(unexpected()),
        Err(error) => Err(error),
    };
    client.shutdown().await;
    print_project(reply?, json, Some("renamed"))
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
