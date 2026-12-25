//! `hn-code sessions summary-choice show|answer`, and commands that meet the question.
use crate::prelude::*;

use client_present::{ChoiceCard, choice_closed, choice_open};
use client_runtime::re_exports::MasterId;
use client_state::re_exports::{ItemId, SessionId, SummaryChoiceId};
use client_state::view::{
    ChoiceEnd, ChoiceQuestion, ChoiceStanding, DeviceInfoView, Intent, IntentFailure, IntentReply,
    Mutation, MutationKind, Q, ReadRequest, SessionView, SummaryChoiceView, SummaryWriter,
    SyncState,
};
use serde_json::{Value, json};

use super::history::loaded_view;
use super::{connect, unexpected};
use crate::approval::other_device;
use crate::args::{AnswerArg, ChoiceAnswerArgs, ChoiceCommand};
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
        let instead = card.old_model_instead().is_some();
        output::line(&answer_commands(session, item, instead))?;
    }
    Ok(())
}

/// How to go on from a question that waits; `instead` when the previous model may answer the
/// message itself.
pub(crate) fn answer_commands(session: Q<SessionId>, item: ItemId, instead: bool) -> String {
    let session = session.id();
    let answers = if instead {
        "old|new|instead"
    } else {
        "old|new"
    };
    format!(
        "answer with `hn-code sessions summary-choice answer {session} {answers}`, or remove the request with `hn-code queue cancel {session} {item}`"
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
    let view = loaded_view(client, session).await?;
    let choice = args
        .choice
        .or_else(|| newest(&view))
        .ok_or_else(|| cli_err!(Rejected, "no question about a summary waits here"))?;
    let read = read(client, session, choice).await?;
    let writer = match args.answer {
        AnswerArg::Old => SummaryWriter::Old,
        AnswerArg::New => SummaryWriter::New,
        AnswerArg::Instead => return instead(client, session, &read, json).await,
    };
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
            return Err(closed(client, session, &read.question, end).await);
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

/// Why an answer to a question that ended before was not taken.
async fn closed(
    client: &mut Client,
    session: Q<SessionId>,
    question: &ChoiceQuestion,
    end: ChoiceEnd,
) -> Error {
    let own = client.own_device(session.master());
    let listed = devices(client, session.master()).await;
    let other = other_device(answered_by(end), own, &listed);
    let wording = choice_closed(end, Some(question), other.as_deref());
    cli_err!(Conflict, crate::error::sentences(&wording))
}

/// Has the previous model answer the waiting message, so that nothing is summarised.
async fn instead(
    client: &mut Client,
    session: Q<SessionId>,
    asked: &SummaryChoiceView,
    json: bool,
) -> Result<Exit, Error> {
    let question = &asked.question;
    if let ChoiceStanding::Closed(end) = asked.standing {
        return Err(closed(client, session, question, end).await);
    }
    let card = ChoiceCard::of(asked);
    let Some((profile, _)) = card.old_model_instead() else {
        return Err(not_offered(&card));
    };
    let failure = match super::queue::queued(client, session, question.item).await? {
        Some(message) => {
            let change = client_present::use_profile(session, &message, profile);
            match client.outcome(Intent::Mutate(change)).await? {
                Ok(IntentReply::QueueItemEdited(_, replayed)) => {
                    return said_instead(question, output::replayed(replayed), json);
                }
                Ok(_) => return Err(unexpected()),
                Err(failure) => {
                    let own = client.own_device(session.master());
                    Error::intent(&failure, own, Some(MutationKind::SetQueueItemOptions))
                }
            }
        }
        None => cli_err!(Rejected, "the message is not queued any more"),
    };
    // Somebody else may have been faster.
    match self::read(client, session, question.id).await?.standing {
        ChoiceStanding::Closed(end) => Err(closed(client, session, question, end).await),
        ChoiceStanding::Open { .. } => Err(failure),
    }
}

fn said_instead(question: &ChoiceQuestion, replayed: bool, json: bool) -> Result<Exit, Error> {
    if json {
        output::json_line(&json!({
            "choice": question.id.to_string(),
            "answer": "instead",
            "replayed": replayed,
        }))?;
    } else {
        output::line(&client_present::old_model_answers(question))?;
    }
    Ok(Exit::Success)
}

/// Why the previous model cannot answer what waits.
fn not_offered(card: &ChoiceCard) -> Error {
    let mut answers = card.answers().iter();
    let old = answers.find(|answer| answer.writer == SummaryWriter::Old);
    match old.filter(|old| !old.reachable) {
        Some(old) => cli_err!(Rejected, old.lines.join(" ")),
        None => cli_err!(
            Rejected,
            "a request for a summary waits, not a message; answer with old or new"
        ),
    }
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
