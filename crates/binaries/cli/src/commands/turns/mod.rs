//! `tau send`, `tau stop`, `tau follow`, and the plain default view.
use crate::prelude::*;

use std::io::Read;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::SessionId;
use client_state::view::{
    BlockKind, BlockState, ContentView, Delivery, DeltaPreference, FollowMode, Intent, IntentReply,
    Mutation, Q, SessionView, StopRequest, SyncState, TranscriptEntry, TurnFinish, TurnOverrides,
};
use serde_json::json;

use super::{connect, resolve_session, unexpected};
use crate::args::{FollowArgs, SendArgs, StopArgs};
use crate::client::{Client, blocking};
use crate::config::Settings;
use crate::output;
use crate::plain::{JsonSink, PlainSink, item_outcome, only_item};

/// Largest message read from stdin.
const MAX_MESSAGE_BYTES: u64 = 1024 * 1024;

/// Queues a turn; with `--wait`, prints it as it commits and exits with its outcome.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for an empty message, connection and request failures.
pub(crate) async fn send(
    settings: &Settings,
    wanted: Option<&str>,
    args: SendArgs,
    json: bool,
) -> Result<Exit, Error> {
    let markdown = match args.text.clone().filter(|text| text != "-") {
        Some(text) => text,
        None => blocking(read_stdin).await?,
    };
    if markdown.trim().is_empty() {
        return Err(cli_err!(Usage, "the message is empty"));
    }
    let (mut client, master) = connect(settings, wanted).await?;
    let result = send_on(&mut client, master, args, markdown, json).await;
    client.shutdown().await;
    result
}

async fn send_on(
    client: &mut Client,
    master: MasterId,
    args: SendArgs,
    markdown: String,
    json: bool,
) -> Result<Exit, Error> {
    let session = Q::new(master, args.session);
    if args.wait {
        open(client, session, FollowMode::Live)?;
    }
    let send = Mutation::SendTurn {
        session,
        markdown,
        overrides: TurnOverrides {
            profile: args.profile,
            mode: args.mode.map(Into::into),
        },
        delivery: if args.steer {
            Delivery::Steer
        } else {
            Delivery::NextTurn
        },
    };
    let IntentReply::Enqueued(item, replayed) = client.request(Intent::Mutate(send)).await? else {
        return Err(unexpected());
    };
    let summary = json!({ "item": output::item(&item), "replayed": output::replayed(replayed) });
    if !args.wait {
        if json {
            output::json_line(&summary)?;
        } else {
            output::line(&format!("queued {}", item.id.id()))?;
        }
        return Ok(Exit::Success);
    }
    let item_id = *item.id.id();
    let mut sink = PlainSink::new();
    let (finish, text) = client
        .watch_session(session, |view| {
            let own = only_item(view, item_id);
            if !json {
                for line in sink.lines(Some(&own)) {
                    output::line(&line)?;
                }
            }
            Ok(item_outcome(view, item_id).map(|finish| (finish.clone(), reply_text(&own))))
        })
        .await?;
    if json {
        output::json_line(&json!({
            "item": summary.get("item"),
            "replayed": summary.get("replayed"),
            "turn": turn_json(&finish, &text),
        }))?;
    }
    Ok(Exit::of_turn(finish.outcome))
}

fn turn_json(finish: &TurnFinish, text: &str) -> serde_json::Value {
    json!({
        "outcome": finish.outcome.to_string(),
        "failure_class": finish.failure_class.map(|class| class.to_string()),
        "message": finish.message,
        "text": text,
    })
}

/// The completed text blocks of the shown turns, joined by blank lines.
fn reply_text(view: &SessionView) -> String {
    let mut parts = Vec::new();
    for turn in view.active_turns() {
        for entry in &turn.entries {
            if let TranscriptEntry::Block(block) = entry
                && block.kind == BlockKind::Text
                && let BlockState::Completed { content, .. } = &block.state
            {
                parts.push(match content {
                    ContentView::Inline(text) => text.clone(),
                    ContentView::Blob { preview, .. } => preview.clone(),
                });
            }
        }
    }
    parts.join("\n\n")
}

/// Stops the running turn, or everything with `--all`.
///
/// # Errors
///
/// Connection and request failures.
pub(crate) async fn stop(
    settings: &Settings,
    wanted: Option<&str>,
    args: StopArgs,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let request = if args.all {
        StopRequest::Everything
    } else {
        StopRequest::RunningTurn
    };
    let stop = Mutation::Stop {
        session: Q::new(master, args.session),
        request,
    };
    let reply = client.request(Intent::Mutate(stop)).await;
    client.shutdown().await;
    let IntentReply::StopAccepted(accepted, replayed) = reply? else {
        return Err(unexpected());
    };
    if json {
        let targets: Vec<_> = accepted
            .targets
            .iter()
            .map(|target| json!({ "item": target.item.to_string(), "state": target.state.to_string() }))
            .collect();
        output::json_line(&json!({
            "stop_item": accepted.stop_item.to_string(),
            "targets": targets,
            "replayed": output::replayed(replayed),
        }))?;
    } else {
        output::line(&format!(
            "stop accepted; {} item(s) reached",
            accepted.targets.len()
        ))?;
    }
    Ok(Exit::Success)
}

/// Prints a session's committed transcript; live until Ctrl-C unless `--replay-only`.
///
/// # Errors
///
/// Connection failures and the session watch's failures.
pub(crate) async fn follow(
    settings: &Settings,
    wanted: Option<&str>,
    args: FollowArgs,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let mode = if args.replay_only {
        FollowMode::ReplayOnly
    } else {
        FollowMode::Live
    };
    let result = follow_on(&mut client, Q::new(master, args.session), mode, json).await;
    client.shutdown().await;
    result
}

/// The default command without a terminal: follow the chosen session live.
///
/// # Errors
///
/// As [`follow`], plus [`ErrorKind::Usage`] when there is no session to open.
pub(crate) async fn follow_default(
    settings: &Settings,
    wanted: Option<&str>,
    session: Option<SessionId>,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let result = match resolve_session(&mut client, master, session).await {
        Ok(session) => follow_on(&mut client, session, FollowMode::Live, json).await,
        Err(error) => Err(error),
    };
    client.shutdown().await;
    result
}

async fn follow_on(
    client: &mut Client,
    session: Q<SessionId>,
    mode: FollowMode,
    json: bool,
) -> Result<Exit, Error> {
    open(client, session, mode)?;
    let mut plain = PlainSink::new();
    let mut records = JsonSink::new();
    client
        .watch_session(session, |view| {
            if json {
                for record in records.records(view) {
                    output::json_line(&record)?;
                }
            } else {
                for line in plain.lines(Some(view)) {
                    output::line(&line)?;
                }
            }
            let replayed = mode == FollowMode::ReplayOnly
                && view.sync == SyncState::Detached
                && view.head_seq > 0;
            Ok(replayed.then_some(Exit::Success))
        })
        .await
}

fn open(client: &Client, session: Q<SessionId>, follow: FollowMode) -> Result<(), Error> {
    let intent = Intent::OpenSession {
        session,
        deltas: DeltaPreference::Off,
        follow,
    };
    client
        .handle()
        .intent(intent)
        .map(drop)
        .map_err(Error::runtime)
}

fn read_stdin() -> Result<String, Error> {
    read_message(std::io::stdin())
}

pub(crate) fn read_message(input: impl Read) -> Result<String, Error> {
    let mut bytes = Vec::new();
    input
        .take(MAX_MESSAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| cli_err!(Usage, "the message on stdin cannot be read", error))?;
    if u64::try_from(bytes.len()).is_ok_and(|len| len > MAX_MESSAGE_BYTES) {
        return Err(cli_err!(Usage, "the message on stdin is too large"));
    }
    String::from_utf8(bytes)
        .map_err(|error| cli_err!(Usage, "the message on stdin is not valid UTF-8", error))
}
