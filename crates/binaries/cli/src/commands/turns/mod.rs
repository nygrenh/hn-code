//! `hn-code send`, `hn-code stop`, `hn-code follow`, and the plain default view.
use crate::prelude::*;

use std::io::Read;

use client_runtime::RuntimeEvent;
use client_runtime::re_exports::MasterId;
use client_state::re_exports::{ProfileId, SessionId, SummaryChoiceId};
use client_state::view::{
    BlockKind, BlockState, ClientEvent, ContentView, Delivery, DeltaPreference, FailureClass,
    FollowMode, Intent, IntentReply, Mutation, Q, ReadRequest, SessionView, StopRequest, SyncState,
    TranscriptEntry, TurnFinish, TurnOverrides, TurnView,
};
use serde_json::json;

use super::choices::{meet, met};
use super::{connect, resolve_session, unexpected};
use crate::args::{FollowArgs, SendArgs, StopArgs};
use crate::client::{Client, blocking};
use crate::config::Settings;
use crate::output;
use crate::plain::{JsonSink, LiveSink, PlainSink, finished_turn, only_item};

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
    let markdown = message_text(args.text.clone()).await?;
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
        open(client, session, FollowMode::Live, DeltaPreference::Off)?;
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
    enqueue_turn(client, session, send, args.wait, json).await
}

/// Queues a turn-creating change; with `wait`, prints the new turn as it
/// commits and exits with its outcome, or prints the question it waits for. The session must already be open when
/// `wait` is set.
///
/// # Errors
///
/// Request failures and the session watch's failures.
pub(crate) async fn enqueue_turn(
    client: &mut Client,
    session: Q<SessionId>,
    mutation: Mutation,
    wait: bool,
    json: bool,
) -> Result<Exit, Error> {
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
    let mut sink = PlainSink::new();
    let mut known = None;
    let (finish, turn, profile) = loop {
        let watched = client
            .watch_session(session, |view| {
                let own = only_item(view, item_id);
                if !json {
                    for line in sink.lines(Some(&own)) {
                        output::line(&line)?;
                    }
                }
                let ended = finished_turn(view, item_id).map(|(turn, finish)| {
                    Watched::Ended((
                        finish.clone(),
                        turn_json(view, (turn, finish), &reply_text(&own)),
                        turn.profile,
                    ))
                });
                Ok(ended.or_else(|| met(view, known).map(Watched::Asked)))
            })
            .await?;
        match watched {
            Watched::Ended(ended) => break ended,
            Watched::Asked(choice) => {
                let mut fields = summary.clone();
                if let Some(fields) = fields.as_object_mut() {
                    fields.insert(String::from("turn"), serde_json::Value::Null);
                }
                if meet(client, session, choice, json.then_some(fields)).await? {
                    return Ok(Exit::ChoiceNeeded);
                }
                known = Some(choice);
            }
        }
    };
    if json {
        output::json_line(&json!({
            "item": summary.get("item"),
            "replayed": summary.get("replayed"),
            "turn": turn,
        }))?;
    }
    if !json && finish.failure_class == Some(FailureClass::ProviderAuth) {
        let name = auth_profile_name(client, session.master(), profile).await;
        output::note(&auth_hint(name.as_deref()))?;
    }
    Ok(Exit::of_turn(finish.outcome))
}

/// What a waiting command saw first.
enum Watched<T> {
    Ended(T),
    /// A person has to answer this question before the request goes on.
    Asked(SummaryChoiceId),
}

/// Names the profile whose key the provider rejected, when the master lists it.
async fn auth_profile_name(
    client: &mut Client,
    master: MasterId,
    profile: Option<ProfileId>,
) -> Option<String> {
    let id = profile?;
    let read = Intent::Read(ReadRequest::ListProfiles(master));
    let IntentReply::Profiles { profiles, .. } = client.request(read).await.ok()? else {
        return None;
    };
    profiles
        .into_iter()
        .find(|view| *view.id.id() == id)
        .map(|profile| profile.name)
}

/// What to do about a rejected API key.
pub(crate) fn auth_hint(profile: Option<&str>) -> String {
    match profile {
        Some(name) => format!(
            "the provider rejected the API key of profile \"{name}\"; replace it with `hn-code profiles update \"{name}\" --set-key`"
        ),
        None => String::from(
            "the provider rejected the API key; replace it with `hn-code profiles update <profile> --set-key`",
        ),
    }
}

fn turn_json(
    view: &SessionView,
    (turn, finish): (&TurnView, &TurnFinish),
    text: &str,
) -> serde_json::Value {
    let mut fields = serde_json::Map::from_iter([
        (String::from("outcome"), json!(finish.outcome.wire_name())),
        (
            String::from("failure_class"),
            json!(finish.failure_class.map(|class| class.wire_name())),
        ),
        (
            String::from("cut"),
            json!(finish.cut.map(output::reply_cut)),
        ),
        (String::from("message"), json!(finish.message)),
        (
            String::from("provider_detail"),
            json!(finish.provider_detail),
        ),
        (String::from("text"), json!(text)),
    ]);
    fields.extend(output::usage_fields(turn));
    fields.insert(String::from("session_cost_usd"), output::session_cost(view));
    serde_json::Value::Object(fields)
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
            .map(|target| json!({ "item": target.item.to_string(), "state": target.state.wire_name() }))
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
    let stream = if args.stream {
        DeltaPreference::OnWithToolArgs
    } else {
        DeltaPreference::Off
    };
    let session = Q::new(master, args.session);
    let result = follow_on(&mut client, session, mode, stream, json || args.stream).await;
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
        Ok(session) => {
            follow_on(
                &mut client,
                session,
                FollowMode::Live,
                DeltaPreference::Off,
                json,
            )
            .await
        }
        Err(error) => Err(error),
    };
    client.shutdown().await;
    result
}

async fn follow_on(
    client: &mut Client,
    session: Q<SessionId>,
    mode: FollowMode,
    deltas: DeltaPreference,
    json: bool,
) -> Result<Exit, Error> {
    open(client, session, mode, deltas)?;
    let mut plain = PlainSink::new();
    let streaming = deltas != DeltaPreference::Off;
    let mut records = JsonSink::new().with_deltas(streaming);
    let mut live = LiveSink::new();
    let on_event = |event: &RuntimeEvent| {
        if !streaming {
            return Ok(());
        }
        let record = match event {
            RuntimeEvent::Client(ClientEvent::Session {
                session: changed,
                change,
            }) if *changed == session => live.record(change),
            // Events were dropped for this reader: live records may be missing.
            RuntimeEvent::Resync { missed } => Some(json!({ "type": "gap", "missed": missed })),
            _ => None,
        };
        record.map_or(Ok(()), |record| output::json_line(&record))
    };
    client
        .watch_session_with(session, on_event, |view| {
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

/// Starts following `session`.
///
/// # Errors
///
/// [`ErrorKind::Runtime`] when the runtime refuses the intent.
pub(crate) fn open(
    client: &Client,
    session: Q<SessionId>,
    follow: FollowMode,
    deltas: DeltaPreference,
) -> Result<(), Error> {
    let intent = Intent::OpenSession {
        session,
        deltas,
        follow,
    };
    client
        .handle()
        .intent(intent)
        .map(drop)
        .map_err(Error::runtime)
}

/// `text`, or stdin when it is `None` or `-`.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for an empty, unreadable or oversized message.
pub(crate) async fn message_text(text: Option<String>) -> Result<String, Error> {
    let markdown = match text.filter(|text| text != "-") {
        Some(text) => text,
        None => blocking(read_stdin).await?,
    };
    if markdown.trim().is_empty() {
        return Err(cli_err!(Usage, "the message is empty"));
    }
    Ok(markdown)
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
