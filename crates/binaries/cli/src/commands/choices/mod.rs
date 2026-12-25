//! `hn-code sessions summary-choice show|answer`, and commands that meet the question.
use crate::prelude::*;

use client_present::{ChoiceCard, choice_closed, choice_open};
use client_runtime::re_exports::MasterId;
use client_state::re_exports::{ItemId, SessionId, SummaryChoiceId};
use client_state::view::{
    ChoiceStanding, DeviceInfoView, Intent, IntentFailure, IntentReply, Mutation, MutationKind, Q,
    ReadRequest, SessionView, SummaryChoiceView, SyncState,
};
use serde_json::{Value, json};

use super::history::loaded_view;
use super::{connect, unexpected};
use crate::approval::other_device;
use crate::args::{ChoiceAnswerArgs, ChoiceCommand};
use crate::client::Client;
use crate::config::Settings;
use crate::output;
use crate::tui::actions::choice::answered_by;

/// Runs one `sessions summary-choice` command.
///
/// # Errors
///
/// [`ErrorKind::Rejected`] when there is nothing to answer or the model cannot be used;
/// [`ErrorKind::Conflict`] when the question ended before; connection and request failures.
pub(crate) async fn run(
    settings: &Settings,
    wanted: Option<&str>,
    command: ChoiceCommand,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let result = match command {
        ChoiceCommand::Show(args) => show(&mut client, Q::new(master, args.session), json).await,
        ChoiceCommand::Answer(args) => answer(&mut client, master, args, json).await,
    };
    client.shutdown().await;
    result
}

/// The question that waits, else the last one.
fn newest(view: &SessionView) -> Option<SummaryChoiceId> {
    let last = view.choices.all.last().map(|choice| choice.question.id);
    choice_open(view).or(last)
}

async fn read(
    client: &mut Client,
    session: Q<SessionId>,
    choice: SummaryChoiceId,
) -> Result<SummaryChoiceView, Error> {
    let read = ReadRequest::ReadSummaryChoice { session, choice };
    match client.request(Intent::Read(read)).await? {
        IntentReply::SummaryChoice(read) => Ok(*read),
        _ => Err(unexpected()),
    }
}

async fn show(client: &mut Client, session: Q<SessionId>, json: bool) -> Result<Exit, Error> {
    let view = loaded_view(client, session).await?;
    let read = match newest(&view) {
        Some(choice) => Some(read(client, session, choice).await?),
        None => None,
    };
    if json {
        let choice = read.as_ref().map(output::summary_choice);
        output::json_line(&json!({ "choice": choice }))?;
    } else if let Some(read) = read {
        print(client, session, &read).await?;
    } else {
        output::note("no question about a summary in this conversation")?;
    }
    Ok(Exit::Success)
}

/// Prints `read` for people, with the commands that answer it while it waits.
async fn print(
    client: &mut Client,
    session: Q<SessionId>,
    read: &SummaryChoiceView,
) -> Result<(), Error> {
    let master = session.master();
    let (choice, item) = (read.question.id, read.question.item);
    let end = match &read.standing {
        ChoiceStanding::Closed(end) => Some(*end),
        ChoiceStanding::Open { .. } => None,
    };
    let own = client.own_device(master);
    let by = end.and_then(answered_by);
    let listed = match other_device(by, own, &[]) {
        Some(_) => devices(client, master).await,
        None => Vec::new(),
    };
    let other = other_device(by, own, &listed);
    let card = ChoiceCard::of(read);
    output::line(&format!(
        "{choice}  {}",
        tui_inline::sanitize(&card.title())
    ))?;
    for line in output::choice_text(&card, other.as_deref()) {
        output::line(&line)?;
    }
    if end.is_none() {
        output::line(&answer_commands(session, item))?;
    }
    Ok(())
}

/// How to go on from a question that waits.
pub(crate) fn answer_commands(session: Q<SessionId>, item: ItemId) -> String {
    let session = session.id();
    format!(
        "answer with `hn-code sessions summary-choice answer {session} old|new`, or remove the request with `hn-code queue cancel {session} {item}`"
    )
}

/// The paired devices, for a name; without them the text says "another device".
async fn devices(client: &mut Client, master: MasterId) -> Vec<DeviceInfoView> {
    let read = Intent::Read(ReadRequest::ListDevices(master));
    match client.request(read).await {
        Ok(IntentReply::Devices(rows)) => rows,
        _ => Vec::new(),
    }
}

async fn answer(
    client: &mut Client,
    master: MasterId,
    args: ChoiceAnswerArgs,
    json: bool,
) -> Result<Exit, Error> {
    let session = Q::new(master, args.session);
    let writer = args.writer.writer();
    let view = loaded_view(client, session).await?;
    let choice = args
        .choice
        .or_else(|| newest(&view))
        .ok_or_else(|| cli_err!(Rejected, "no question about a summary waits here"))?;
    let read = read(client, session, choice).await?;
    let card = ChoiceCard::of(&read);
    // An ended question is still sent: the same key gets the same answer again.
    let blocked = card
        .answers()
        .iter()
        .find(|answer| answer.writer == writer && !answer.usable);
    if let Some(blocked) = blocked {
        return Err(cli_err!(Rejected, blocked.lines.join(" ")));
    }
    let respond = Mutation::RespondSummaryChoice {
        session,
        choice,
        writer,
    };
    let own = client.own_device(master);
    let reply = match client.outcome(Intent::Mutate(respond)).await? {
        Ok(reply) => reply,
        Err(IntentFailure::ChoiceClosed(end)) => {
            let listed = devices(client, master).await;
            let other = other_device(answered_by(end), own, &listed);
            let wording = choice_closed(end, Some(&read.question), other.as_deref());
            return Err(cli_err!(Conflict, crate::error::sentences(&wording)));
        }
        Err(failure) => {
            let change = Some(MutationKind::RespondSummaryChoice);
            return Err(Error::intent(&failure, own, change));
        }
    };
    let IntentReply::ChoiceResponded(responded, replayed) = reply else {
        return Err(unexpected());
    };
    if json {
        output::json_line(&json!({
            "choice": responded.choice.to_string(),
            "answer": responded.writer.wire_name(),
            "replayed": output::replayed(replayed),
        }))?;
    } else {
        output::line(&client_present::choice_taken(
            responded.writer,
            &read.question,
        ))?;
    }
    Ok(Exit::Success)
}

/// The question that holds up the queue of a live `view`, unless it is `known` to have ended.
pub(super) fn met(view: &SessionView, known: Option<SummaryChoiceId>) -> Option<SummaryChoiceId> {
    let open = choice_open(view).filter(|_| view.sync == SyncState::Live);
    open.filter(|choice| Some(*choice) != known)
}

/// Prints the question that a waiting command met. The request stays queued.
///
/// `false` when the question ended meanwhile, so the command goes on waiting.
///
/// # Errors
///
/// Request failures, also when the question cannot be read.
pub(super) async fn meet(
    client: &mut Client,
    session: Q<SessionId>,
    choice: SummaryChoiceId,
    command: Option<Value>,
) -> Result<bool, Error> {
    let read = read(client, session, choice).await?;
    if matches!(read.standing, ChoiceStanding::Closed(_)) {
        return Ok(false);
    }
    match command {
        Some(mut fields) => {
            if let Some(fields) = fields.as_object_mut() {
                let choice = output::summary_choice(&read);
                fields.insert(String::from("summary_choice"), choice);
            }
            output::json_line(&fields)?;
        }
        None => print(client, session, &read).await?,
    }
    Ok(true)
}
