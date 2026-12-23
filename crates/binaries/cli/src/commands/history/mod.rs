//! `hn-code regenerate|edit-resend|retry`, `hn-code branch …`, `hn-code policy set` and
//! `hn-code title generate`: turn-lane changes against the session history.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::{SessionId, TurnId};
use client_state::view::{
    AllowRule, ApprovalTimeoutChange, ContentView, DeltaPreference, FollowMode, Intent,
    IntentReply, MessageOrigin, Mutation, ProfileChange, Q, ReadRequest, SessionView, SyncState,
    ToolEffect, TranscriptEntry, TurnOverrides, TurnState, WorkItemView,
};
use serde_json::json;

use super::turns::{enqueue_turn, message_text, open};
use super::{connect, unexpected};
use crate::approval::parse_rule_of;
use crate::args::{
    BranchList, BranchSwitch, EditResendArgs, OverrideArgs, PolicySet, RegenerateArgs, RetryArgs,
};
use crate::client::Client;
use crate::config::Settings;
use crate::output;

/// Allow-rules one policy edit may add or remove.
const MAX_RULE_CHANGES: usize = 16;

fn overrides(args: &OverrideArgs) -> TurnOverrides {
    TurnOverrides {
        profile: args.profile,
        mode: args.mode.map(Into::into),
    }
}

/// Opens `session` live and waits until its history is replayed.
///
/// # Errors
///
/// [`ErrorKind::Timeout`] when replay does not finish before the deadline;
/// the session watch's failures.
pub(crate) async fn loaded_view(
    client: &mut Client,
    session: Q<SessionId>,
) -> Result<SessionView, Error> {
    open(client, session, FollowMode::Live, DeltaPreference::Off)?;
    let deadline = client.deadline();
    let watch = client.watch_session(session, |view| {
        Ok((view.sync == SyncState::Live).then(|| view.clone()))
    });
    tokio::time::timeout_at(deadline, watch)
        .await
        .map_err(|_elapsed| cli_err!(Timeout, "the session history did not load in time"))?
}

/// Runs a turn again as a new branch.
///
/// # Errors
///
/// [`ErrorKind::Usage`] when the session has no turn to regenerate; connection
/// and request failures.
pub(crate) async fn regenerate(
    settings: &Settings,
    wanted: Option<&str>,
    args: RegenerateArgs,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let result = regenerate_on(&mut client, master, args, json).await;
    client.shutdown().await;
    result
}

async fn regenerate_on(
    client: &mut Client,
    master: MasterId,
    args: RegenerateArgs,
    json: bool,
) -> Result<Exit, Error> {
    let session = Q::new(master, args.session);
    let turn = match args.turn {
        Some(turn) => {
            if args.wait {
                open(client, session, FollowMode::Live, DeltaPreference::Off)?;
            }
            turn
        }
        None => {
            let view = loaded_view(client, session).await?;
            last_turn(&view)
                .ok_or_else(|| cli_err!(Usage, "the session has no turn to regenerate"))?
        }
    };
    let regenerate = Mutation::Regenerate {
        session,
        turn,
        overrides: overrides(&args.overrides),
    };
    enqueue_turn(client, session, regenerate, args.wait, json).await
}

/// The last turn of the active branch.
pub(crate) fn last_turn(view: &SessionView) -> Option<TurnId> {
    view.active_path.last().copied()
}

/// Replaces a turn's message and resends it as a new branch.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for an empty message; connection and request failures.
pub(crate) async fn edit_resend(
    settings: &Settings,
    wanted: Option<&str>,
    args: EditResendArgs,
    json: bool,
) -> Result<Exit, Error> {
    let markdown = message_text(args.text.clone()).await?;
    let (mut client, master) = connect(settings, wanted).await?;
    let session = Q::new(master, args.session);
    let edit = Mutation::EditAndResend {
        session,
        turn: args.turn,
        markdown,
        overrides: overrides(&args.overrides),
    };
    let result = match args
        .wait
        .then(|| open(&client, session, FollowMode::Live, DeltaPreference::Off))
        .transpose()
    {
        Ok(_) => enqueue_turn(&mut client, session, edit, args.wait, json).await,
        Err(error) => Err(error),
    };
    client.shutdown().await;
    result
}

/// Retries a failed, interrupted or stopped item as a new linked item.
///
/// # Errors
///
/// Connection and request failures; an item in another state is
/// [`ErrorKind::Conflict`] or [`ErrorKind::Rejected`].
pub(crate) async fn retry(
    settings: &Settings,
    wanted: Option<&str>,
    args: RetryArgs,
    json: bool,
) -> Result<Exit, Error> {
    let changed = args.profile.is_some() || args.mode.is_some();
    let overrides = changed.then(|| TurnOverrides {
        profile: args.profile,
        mode: args.mode.map(Into::into),
    });
    let reply = super::catalog::ask(settings, wanted, |master| {
        Intent::Mutate(Mutation::Retry {
            session: Q::new(master, args.session),
            item: args.item,
            overrides,
        })
    })
    .await?;
    print_enqueued(reply, json, None)
}

/// Prints an `Enqueued` reply; `extra` adds fields to the JSON object.
pub(crate) fn print_enqueued(
    reply: IntentReply,
    json: bool,
    extra: Option<(&str, serde_json::Value)>,
) -> Result<Exit, Error> {
    let IntentReply::Enqueued(item, replayed) = reply else {
        return Err(unexpected());
    };
    if json {
        let mut value =
            json!({ "item": output::item(&item), "replayed": output::replayed(replayed) });
        if let (Some((key, extra)), Some(object)) = (extra, value.as_object_mut()) {
            object.insert(key.to_owned(), extra);
        }
        output::json_line(&value)?;
    } else {
        output::line(&enqueued_text(&item))?;
    }
    Ok(Exit::Success)
}

fn enqueued_text(item: &WorkItemView) -> String {
    format!(
        "queued {} ({})",
        item.id.id(),
        client_present::item_kind(item.kind).headline(client_present::Case::Lower)
    )
}

/// Prints the turn tree.
///
/// # Errors
///
/// Connection failures and the session watch's failures.
pub(crate) async fn branch_list(
    settings: &Settings,
    wanted: Option<&str>,
    args: BranchList,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let view = loaded_view(&mut client, Q::new(master, args.session)).await;
    client.shutdown().await;
    let view = view?;
    if json {
        output::json_line(&tree_json(&view))?;
    } else {
        for line in tree_lines(&view) {
            output::line(&line)?;
        }
    }
    Ok(Exit::Success)
}

/// One line per turn in start order, indented by depth; `*` marks the active path.
pub(crate) fn tree_lines(view: &SessionView) -> Vec<String> {
    view.turns
        .iter()
        .map(|turn| {
            let depth = view.path_to(turn.id).len().saturating_sub(1);
            let active = if view.is_on_active_path(turn.id) {
                "*"
            } else {
                " "
            };
            let position = view
                .branch_position(turn.id)
                .filter(|position| position.count > 1)
                .map(|position| format!(" ‹{}/{}›", position.index + 1, position.count))
                .unwrap_or_default();
            format!(
                "{active} {}{}{position} {}  {}",
                "  ".repeat(depth),
                turn.id,
                turn_state(&turn.state),
                preview(turn.entries.as_slice())
            )
        })
        .collect()
}

fn tree_json(view: &SessionView) -> serde_json::Value {
    let turns: Vec<_> = view
        .turns
        .iter()
        .map(|turn| {
            let position = view.branch_position(turn.id);
            json!({
                "id": turn.id.to_string(),
                "parent": turn.parent.map(|parent| parent.to_string()),
                "supersedes": turn.supersedes.map(|turn| turn.to_string()),
                "item": turn.item_id.to_string(),
                "index": position.map(|position| position.index),
                "siblings": position.map(|position| position.count),
                "active": view.is_on_active_path(turn.id),
                "state": match &turn.state {
                    TurnState::Running { .. } => "running",
                    TurnState::Finished(finish) => finish.outcome.wire_name(),
                },
                "preview": preview(turn.entries.as_slice()),
            })
        })
        .collect();
    json!({
        "active_leaf": view.active_leaf.map(|turn| turn.to_string()),
        "turns": turns,
    })
}

fn turn_state(state: &TurnState) -> String {
    match state {
        TurnState::Finished(finish) => {
            client_present::turn_outcome(finish.outcome).headline(client_present::Case::Lower)
        }
        TurnState::Running { .. } => String::from("running"),
    }
}

/// The opening message's first line, at most 60 characters.
fn preview(entries: &[TranscriptEntry]) -> String {
    let text = entries.iter().find_map(|entry| match entry {
        TranscriptEntry::User(message) if message.origin == MessageOrigin::TurnStart => {
            Some(match &message.content {
                ContentView::Inline(text) => text.as_str(),
                ContentView::Blob { preview, .. } => preview.as_str(),
            })
        }
        TranscriptEntry::User(_) | TranscriptEntry::Block(_) | TranscriptEntry::Tool(_) => None,
    });
    text.unwrap_or_default()
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(60)
        .collect()
}

/// Switches the active branch to the one through `turn`.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for a turn the session does not have; connection and
/// request failures.
pub(crate) async fn branch_switch(
    settings: &Settings,
    wanted: Option<&str>,
    args: BranchSwitch,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let result = switch_on(&mut client, master, &args).await;
    client.shutdown().await;
    let (leaf, reply) = result?;
    print_enqueued(reply, json, Some(("leaf", json!(leaf.to_string()))))
}

async fn switch_on(
    client: &mut Client,
    master: MasterId,
    args: &BranchSwitch,
) -> Result<(TurnId, IntentReply), Error> {
    let session = Q::new(master, args.session);
    let view = loaded_view(client, session).await?;
    let leaf = if args.exact {
        view.turn(args.turn).map(|turn| turn.id)
    } else {
        view.newest_leaf_from(args.turn)
    }
    .ok_or_else(|| cli_err!(Usage, "the session has no such turn"))?;
    let switch = Mutation::SetActiveBranch { session, leaf };
    Ok((leaf, client.request(Intent::Mutate(switch)).await?))
}

/// Queues a policy edit.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for no change, a malformed rule or too many rule
/// changes, before connecting; connection and request failures.
pub(crate) async fn policy_set(
    settings: &Settings,
    wanted: Option<&str>,
    args: PolicySet,
    json: bool,
) -> Result<Exit, Error> {
    let add_rules = args
        .allow
        .iter()
        .map(|rule| parse_rule_of(rule, "--allow"))
        .collect::<Result<Vec<_>, _>>()?;
    if add_rules.len() > MAX_RULE_CHANGES || args.remove_rule.len() > MAX_RULE_CHANGES {
        return Err(cli_err!(
            Usage,
            "at most 16 rules can be added and 16 removed at once"
        ));
    }
    let default_profile = match (args.profile, args.clear_profile) {
        (Some(profile), _) => ProfileChange::Set(profile),
        (None, true) => ProfileChange::Clear,
        (None, false) => ProfileChange::Keep,
    };
    let approval_timeout = match (args.approval_timeout, args.no_approval_timeout) {
        (Some(seconds), _) => ApprovalTimeoutChange::Seconds(seconds),
        (None, true) => ApprovalTimeoutChange::Unlimited,
        (None, false) => ApprovalTimeoutChange::Keep,
    };
    let unchanged = args.mode.is_none()
        && default_profile == ProfileChange::Keep
        && approval_timeout == ApprovalTimeoutChange::Keep
        && add_rules.is_empty()
        && args.remove_rule.is_empty();
    if unchanged {
        return Err(cli_err!(
            Usage,
            "nothing to change; see `hn-code policy set --help`"
        ));
    }
    let (mut client, master) = connect(settings, wanted).await?;
    let session = Q::new(master, args.session);
    let reply = match bound_rules(&mut client, session, add_rules).await {
        Ok(add_rules) => {
            let change = Mutation::SetPolicy {
                session,
                mode: args.mode.map(Into::into),
                default_profile,
                add_rules,
                remove_rules: args.remove_rule,
                approval_timeout,
            };
            client.request(Intent::Mutate(change)).await
        }
        Err(error) => Err(error),
    };
    client.shutdown().await;
    print_enqueued(reply?, json, None)
}

/// Binds command rules to the environment the session's commands run in now; without it
/// they would hold only in the baseline.
async fn bound_rules(
    client: &mut Client,
    session: Q<SessionId>,
    mut rules: Vec<AllowRule>,
) -> Result<Vec<AllowRule>, Error> {
    let commands = |rule: &AllowRule| rule.effect == ToolEffect::RunProcess;
    if !rules.iter().any(commands) {
        return Ok(rules);
    }
    let read = Intent::Read(ReadRequest::GetSession(session));
    let IntentReply::SessionDetail(detail) = client.request(read).await? else {
        return Err(unexpected());
    };
    let project = Q::new(session.master(), detail.row.project);
    let environment = super::environment::active(client, project).await?;
    for rule in rules.iter_mut().filter(|rule| commands(rule)) {
        rule.environment = environment;
    }
    Ok(rules)
}

/// Queues title generation.
///
/// # Errors
///
/// Connection and request failures.
pub(crate) async fn generate_title(
    settings: &Settings,
    wanted: Option<&str>,
    session: SessionId,
    json: bool,
) -> Result<Exit, Error> {
    let reply = super::catalog::ask(settings, wanted, |master| {
        Intent::Mutate(Mutation::GenerateTitle {
            session: Q::new(master, session),
        })
    })
    .await?;
    print_enqueued(reply, json, None)
}
