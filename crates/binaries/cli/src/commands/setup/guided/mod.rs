//! Reviewed project registration, session creation and device invitation.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::{ProfileId, ProjectId};
use client_state::view::{
    IncludeArchived, Intent, IntentReply, Mode, Mutation, Q, ReadRequest, SessionPolicyChoice,
};

use super::{
    choices,
    prompt::{InputVisibility::Visible, Session},
};
use crate::{client::Client, output};

pub(super) async fn project(
    client: &mut Client,
    master: MasterId,
    prompts: &mut Session,
) -> Result<Exit, Error> {
    output::line("Register a repository on the master's machine, then create its first session.")?;
    let profile = choices::model(client, master, prompts).await?;
    let mode = choices::mode(client, master, prompts).await?;
    let name = prompts.read("Project name: ", Visible).await?;
    let path = prompts
        .read("Absolute repository path on the master: ", Visible)
        .await?;
    let branch = prompts
        .read("Default branch (Enter to detect): ", Visible)
        .await?;
    if name.trim().is_empty() || path.trim().is_empty() {
        return Err(cli_err!(
            Usage,
            "project name and repository path are required"
        ));
    }
    output::line(&format!(
        "Register project: {}\nRepository on master: {}\nDefault branch: {}",
        name.trim(),
        path.trim(),
        if branch.trim().is_empty() {
            "detect"
        } else {
            branch.trim()
        }
    ))?;
    if !choices::confirm(prompts, "Register project? [y/N]: ").await? {
        output::line("Project was not registered.")?;
        return Ok(Exit::Success);
    }
    let IntentReply::Project(project, _) = client
        .request(Intent::Mutate(Mutation::RegisterProject {
            master,
            name: name.trim().to_owned(),
            repo_path: path.trim().to_owned(),
            default_branch: (!branch.trim().is_empty()).then(|| branch.trim().to_owned()),
        }))
        .await?
    else {
        return Err(super::super::unexpected());
    };
    output::line(&format!(
        "Project {} registered. Registration is saved even if session setup is cancelled or fails; retry with `tau sessions setup`.",
        project.name
    ))?;
    session(
        client,
        master,
        prompts,
        Some((*project.id.id(), project.name)),
        Some((profile, mode)),
    )
    .await
}

pub(super) async fn session(
    client: &mut Client,
    master: MasterId,
    prompts: &mut Session,
    project: Option<(ProjectId, String)>,
    selected: Option<((ProfileId, String), Mode)>,
) -> Result<Exit, Error> {
    let (project, name) = match project {
        Some(project) => project,
        None => {
            let IntentReply::Projects(rows) = client
                .request(Intent::Read(ReadRequest::ListProjects {
                    master,
                    include_archived: IncludeArchived::No,
                }))
                .await?
            else {
                return Err(super::super::unexpected());
            };
            let labels = rows
                .iter()
                .map(|row| format!("{} ({})", row.name, row.repo_path))
                .collect::<Vec<_>>();
            let index = choices::choose(
                prompts,
                "project (register one with `tau projects setup` if needed)",
                &labels,
            )
            .await?;
            {
                let row = choices::item(&rows, index)?;
                (*row.id.id(), row.name.clone())
            }
        }
    };
    let ((profile, model), mode) = match selected {
        Some(selected) => selected,
        None => (
            choices::model(client, master, prompts).await?,
            choices::mode(client, master, prompts).await?,
        ),
    };
    let title = prompts
        .read("Session title (Enter for automatic): ", Visible)
        .await?;
    output::line(&format!(
        "Project: {name}\nModel: {model}\nMode: {mode}\nTitle: {}",
        if title.trim().is_empty() {
            "automatic"
        } else {
            title.trim()
        }
    ))?;
    if !choices::confirm(prompts, "Create session? [y/N]: ").await? {
        output::line("Session was not created.")?;
        return Ok(Exit::Success);
    }
    let IntentReply::Session(row, _) = client
        .request(Intent::Mutate(Mutation::CreateSession {
            project: Q::new(master, project),
            title: (!title.trim().is_empty()).then(|| title.trim().to_owned()),
            policy: Some(SessionPolicyChoice {
                mode,
                default_profile: Some(profile),
            }),
        }))
        .await?
    else {
        return Err(super::super::unexpected());
    };
    output::line(&format!(
        "Session created: {}\nOpen it with: tau --master {master} --session {}",
        row.id.id(),
        row.id.id()
    ))?;
    Ok(Exit::Success)
}
