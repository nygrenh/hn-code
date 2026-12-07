//! `hn-code exec`, `hn-code commit`, `hn-code apply`: workspace-lane items.
use crate::prelude::*;

use std::path::{Component, Path};

use client_runtime::re_exports::MasterId;
use client_state::re_exports::SessionId;
use client_state::view::{
    ApplyTarget, DeltaPreference, FollowMode, Intent, IntentReply, Mutation, Q,
    WorkspaceActionResult, WorkspaceActionState,
};
use serde_json::json;

use super::{connect, unexpected};
use crate::args::{ApplyArgs, CommitArgs, ExecArgs};
use crate::client::Client;
use crate::config::Settings;
use crate::output;

/// Queues a command in the session worktree.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for a working directory outside the worktree, before
/// connecting; connection and request failures.
pub(crate) async fn exec(
    settings: &Settings,
    wanted: Option<&str>,
    args: ExecArgs,
    json: bool,
) -> Result<Exit, Error> {
    check_cwd(&args.cwd)?;
    let (mut client, master) = connect(settings, wanted).await?;
    let execute = Mutation::Execute {
        session: Q::new(master, args.session),
        argv: args.argv,
        cwd: args.cwd,
        timeout_s: args.timeout_s,
    };
    let result = enqueue(&mut client, master, args.session, execute, args.wait, json).await;
    client.shutdown().await;
    result
}

/// Queues a commit of the session worktree.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for an empty message; connection and request failures.
pub(crate) async fn commit(
    settings: &Settings,
    wanted: Option<&str>,
    args: CommitArgs,
    json: bool,
) -> Result<Exit, Error> {
    if args.message.trim().is_empty() {
        return Err(cli_err!(Usage, "the commit message is empty"));
    }
    let (mut client, master) = connect(settings, wanted).await?;
    let commit = Mutation::Commit {
        session: Q::new(master, args.session),
        message: args.message,
    };
    let result = enqueue(&mut client, master, args.session, commit, args.wait, json).await;
    client.shutdown().await;
    result
}

/// Queues merging the session branch into the repository.
///
/// # Errors
///
/// Connection and request failures.
pub(crate) async fn apply(
    settings: &Settings,
    wanted: Option<&str>,
    args: ApplyArgs,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let apply = Mutation::Apply {
        session: Q::new(master, args.session),
        target: args
            .target
            .map_or(ApplyTarget::DefaultBranch, ApplyTarget::Branch),
    };
    let result = enqueue(&mut client, master, args.session, apply, args.wait, json).await;
    client.shutdown().await;
    result
}

/// Refuses a working directory that is absolute or leaves the worktree.
///
/// # Errors
///
/// [`ErrorKind::Usage`]; nothing is sent.
pub(crate) fn check_cwd(cwd: &str) -> Result<(), Error> {
    let path = Path::new(cwd);
    let absolute = path.has_root()
        || cwd.starts_with(['/', '\\'])
        || path
            .components()
            .any(|component| matches!(component, Component::Prefix(_)));
    if absolute {
        return Err(cli_err!(
            Usage,
            "--cwd must be relative to the session worktree"
        ));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(cli_err!(
            Usage,
            "--cwd must stay inside the session worktree"
        ));
    }
    if cwd.contains('\0') {
        return Err(cli_err!(Usage, "--cwd contains a NUL byte"));
    }
    Ok(())
}

async fn enqueue(
    client: &mut Client,
    master: MasterId,
    session: SessionId,
    mutation: Mutation,
    wait: bool,
    json: bool,
) -> Result<Exit, Error> {
    let session = Q::new(master, session);
    if wait {
        let open = Intent::OpenSession {
            session,
            deltas: DeltaPreference::Off,
            follow: FollowMode::Live,
        };
        client.handle().intent(open).map_err(Error::runtime)?;
    }
    let IntentReply::Enqueued(item, replayed) = client.request(Intent::Mutate(mutation)).await?
    else {
        return Err(unexpected());
    };
    let summary = json!({ "item": output::item(&item), "replayed": output::replayed(replayed) });
    if !wait {
        if json {
            output::json_line(&summary)?;
        } else {
            output::line(&format!("queued {}", item.id.id()))?;
        }
        return Ok(Exit::Success);
    }
    let item_id = *item.id.id();
    let result = client
        .watch_session(session, |view| {
            Ok(view
                .workspace_action(item_id)
                .and_then(|action| match &action.state {
                    WorkspaceActionState::Finished(result) => Some(result.clone()),
                    WorkspaceActionState::Running(_) => None,
                }))
        })
        .await?;
    if json {
        output::json_line(&json!({
            "item": summary.get("item"),
            "replayed": summary.get("replayed"),
            "result": output::action_result(&result),
        }))?;
    } else {
        print_result(&result)?;
    }
    Ok(Exit::of_action(result.outcome))
}

fn print_result(result: &WorkspaceActionResult) -> Result<(), Error> {
    for line in result.output_preview.lines() {
        output::line(line)?;
    }
    let mut parts = vec![
        client_present::workspace_outcome(result.outcome).headline(client_present::Case::Lower),
    ];
    if let Some(code) = result.exit_code {
        parts.push(format!("exit {code}"));
    }
    if let Some(after) = &result.revision_after {
        parts.push(format!("revision {after}"));
    }
    output::line(&format!("─ {}", parts.join(" · ")))
}
