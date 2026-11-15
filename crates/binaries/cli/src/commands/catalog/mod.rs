//! `tau sessions …`, `tau projects …` and `tau profiles …`.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::ProjectId;
use client_state::view::{
    IncludeArchived, Intent, IntentReply, Mutation, ProfileParams, Q, ReadRequest, SecretBytes,
    SessionPolicyChoice,
};
use serde_json::json;

use super::{connect, unexpected};
use crate::args::{ProfilesAdd, ProjectsAdd, ProjectsLs, SessionsLs, SessionsNew};
use crate::client::{Client, blocking};
use crate::config::Settings;
use crate::output;
use crate::secret::read_secret;

pub(crate) const fn archived(include: bool) -> IncludeArchived {
    if include {
        IncludeArchived::Yes
    } else {
        IncludeArchived::No
    }
}

/// Connects, sends one intent, shuts down, and returns the reply.
///
/// # Errors
///
/// Connection and request failures.
pub(crate) async fn ask(
    settings: &Settings,
    wanted: Option<&str>,
    intent: impl FnOnce(MasterId) -> Intent,
) -> Result<IntentReply, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let reply = client.request(intent(master)).await;
    client.shutdown().await;
    reply
}

/// # Errors
///
/// Connection and request failures; see [`Client::request`].
pub(crate) async fn list_sessions(
    settings: &Settings,
    wanted: Option<&str>,
    args: SessionsLs,
    json: bool,
) -> Result<Exit, Error> {
    let reply = ask(settings, wanted, |master| {
        Intent::Read(ReadRequest::ListSessions {
            master,
            project: args.project,
            include_archived: archived(args.archived),
            after: None,
            limit: args.limit,
        })
    })
    .await?;
    let IntentReply::Sessions { rows, next } = reply else {
        return Err(unexpected());
    };
    if json {
        let sessions: Vec<_> = rows.iter().map(output::session).collect();
        output::json_line(&json!({ "sessions": sessions, "more": next.is_some() }))?;
    } else {
        for row in &rows {
            output::line(&output::session_text(row))?;
        }
    }
    Ok(Exit::Success)
}

/// # Errors
///
/// [`ErrorKind::Usage`] when no project is given and the master does not
/// have exactly one; connection and request failures.
pub(crate) async fn new_session(
    settings: &Settings,
    wanted: Option<&str>,
    args: SessionsNew,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let result = create_session(&mut client, master, args).await;
    client.shutdown().await;
    let IntentReply::Session(row, replayed) = result? else {
        return Err(unexpected());
    };
    if json {
        output::json_line(
            &json!({ "session": output::session(&row), "replayed": output::replayed(replayed) }),
        )?;
    } else {
        output::line(&row.id.id().to_string())?;
    }
    Ok(Exit::Success)
}

async fn create_session(
    client: &mut Client,
    master: MasterId,
    args: SessionsNew,
) -> Result<IntentReply, Error> {
    let project = match args.project {
        Some(project) => project,
        None => only_project(client, master).await?,
    };
    let policy = args.mode.map(|mode| SessionPolicyChoice {
        mode: mode.into(),
        default_profile: args.profile,
    });
    let create = Mutation::CreateSession {
        project: Q::new(master, project),
        title: args.title,
        policy,
    };
    client.request(Intent::Mutate(create)).await
}

/// The master's only active project.
///
/// # Errors
///
/// [`ErrorKind::Usage`] when it has none or several.
pub(crate) async fn only_project(
    client: &mut Client,
    master: MasterId,
) -> Result<ProjectId, Error> {
    let read = ReadRequest::ListProjects {
        master,
        include_archived: IncludeArchived::No,
    };
    let IntentReply::Projects(projects) = client.request(Intent::Read(read)).await? else {
        return Err(unexpected());
    };
    match projects.as_slice() {
        [project] => Ok(*project.id.id()),
        [] => Err(cli_err!(
            Usage,
            "the master has no project; add one with `tau projects add`"
        )),
        _ => Err(cli_err!(
            Usage,
            "the master has several projects; choose one with --project"
        )),
    }
}

/// # Errors
///
/// Connection and request failures; a repository the master rejects is
/// [`ErrorKind::Rejected`].
pub(crate) async fn add_project(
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
    let IntentReply::Project(project, replayed) = reply else {
        return Err(unexpected());
    };
    if json {
        output::json_line(
            &json!({ "project": output::project(&project), "replayed": output::replayed(replayed) }),
        )?;
    } else {
        output::line(&output::project_text(&project))?;
    }
    Ok(Exit::Success)
}

/// # Errors
///
/// Connection and request failures.
pub(crate) async fn list_projects(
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

/// Adds a profile; its API key is read from stdin before connecting.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for an empty key, connection and request failures.
pub(crate) async fn add_profile(
    settings: &Settings,
    wanted: Option<&str>,
    args: ProfilesAdd,
    json: bool,
) -> Result<Exit, Error> {
    let secret = if args.no_secret {
        None
    } else {
        let input = blocking(|| read_secret("API key: ")).await?;
        if input.is_empty() {
            return Err(cli_err!(
                Usage,
                "empty API key; pass --no-secret to store none"
            ));
        }
        Some(SecretBytes::new(input.take()))
    };
    let params = ProfileParams {
        max_output_tokens: args.max_output_tokens,
        temperature_milli: args.temperature_milli,
        reasoning: args.reasoning.map(Into::into),
    };
    let reply = ask(settings, wanted, |master| {
        Intent::Mutate(Mutation::AddProfile {
            master,
            name: args.name,
            provider_kind: args.provider,
            model: args.model,
            base_url: args.base_url,
            params,
            secret,
        })
    })
    .await?;
    let IntentReply::Profile(profile, replayed) = reply else {
        return Err(unexpected());
    };
    if json {
        output::json_line(
            &json!({ "profile": output::profile(&profile), "replayed": output::replayed(replayed) }),
        )?;
    } else {
        output::line(&output::profile_text(&profile))?;
    }
    Ok(Exit::Success)
}

/// # Errors
///
/// Connection and request failures.
pub(crate) async fn list_profiles(
    settings: &Settings,
    wanted: Option<&str>,
    json: bool,
) -> Result<Exit, Error> {
    let reply = ask(settings, wanted, |master| {
        Intent::Read(ReadRequest::ListProfiles(master))
    })
    .await?;
    let IntentReply::Profiles {
        profiles,
        title_profile,
    } = reply
    else {
        return Err(unexpected());
    };
    if json {
        let list: Vec<_> = profiles.iter().map(output::profile).collect();
        output::json_line(&json!({
            "profiles": list,
            "title_profile": title_profile.map(|profile| profile.to_string()),
        }))?;
    } else {
        for profile in &profiles {
            output::line(&output::profile_text(profile))?;
        }
    }
    Ok(Exit::Success)
}
