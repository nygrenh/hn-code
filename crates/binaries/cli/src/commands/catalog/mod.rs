//! `hn-code sessions new` and the one-intent helpers.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::ProjectId;
use client_state::view::{
    IncludeArchived, Intent, IntentReply, Mutation, Q, ReadRequest, SessionPolicyChoice,
};
use serde_json::json;

use super::{connect, unexpected};
use crate::args::SessionsNew;
use crate::client::Client;
use crate::config::Settings;
use crate::output;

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
    let policy = (args.mode.is_some() || args.profile.is_some()).then(|| SessionPolicyChoice {
        mode: args.mode.map(Into::into),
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
            "the master has no project; add one with `hn-code projects add`"
        )),
        _ => Err(cli_err!(
            Usage,
            "the master has several projects; choose one with --project"
        )),
    }
}
