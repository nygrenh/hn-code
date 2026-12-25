//! `hn-code sessions summarise|summary|undo-summary|redo-summary`.
use crate::prelude::*;

use client_present::{SummariseText, summary_refusal};
use client_runtime::re_exports::MasterId;
use client_state::re_exports::{ItemId, SessionId};
use client_state::view::{
    ContentView, ContextRootView, ContextSeed, Intent, IntentReply, Mutation, Q, ReadRequest,
    SessionView, SummaryProblem, SummaryState, SummaryView, WorkItemView,
};
use serde_json::json;

use super::choices::{meet, met};
use super::history::loaded_view;
use super::{connect, stored_text, unexpected};
use crate::args::SessionsSummarise;
use crate::client::Client;
use crate::config::Settings;
use crate::output;

/// What to do with the summary in use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Change {
    Undo,
    Redo,
}

/// Asks for a summary and waits until it is written or not.
///
/// Ctrl-C ends the wait, not the summary; `hn-code stop` ends that.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for a focus that is too long, [`ErrorKind::Rejected`] when the master
/// refuses it; connection and request failures.
pub(crate) async fn summarise(
    settings: &Settings,
    wanted: Option<&str>,
    args: SessionsSummarise,
    json: bool,
) -> Result<Exit, Error> {
    let SummariseText::Ask(focus) = SummariseText::new(&args.focus) else {
        return Err(cli_err!(Usage, SummariseText::too_long()));
    };
    let (mut client, master) = connect(settings, wanted).await?;
    let session = Q::new(master, args.session);
    let result = summarise_on(&mut client, session, focus, json).await;
    client.shutdown().await;
    result
}

async fn summarise_on(
    client: &mut Client,
    session: Q<SessionId>,
    focus: Option<String>,
    json: bool,
) -> Result<Exit, Error> {
    loaded_view(client, session).await?;
    let ask = Mutation::Summarise { session, focus };
    let Some((item, replayed)) = enqueue(client, session, ask, json).await? else {
        return Ok(Exit::ChoiceNeeded);
    };
    let watch = client.watch_session(session, |view| {
        let runs = &view.summaries.runs;
        let run = runs.iter().find(|run| run.item == item);
        let ended = run.filter(|run| !run.state.is_running());
        Ok(ended.map(|run| (view.clone(), run.clone())))
    });
    let (view, run) = watch.await?;
    let root = match run.state {
        SummaryState::Written { root, .. } => view.summaries.root(root),
        SummaryState::Running { .. } | SummaryState::Failed { .. } => None,
    };
    if json {
        output::json_line(&json!({
            "run": output::summary_run(&run),
            "root": root.map(|root| output::context_root(&view, root, None)),
            "session_cost_usd": output::session_cost(&view),
            "replayed": replayed,
        }))?;
    } else {
        let marker = root.map_or_else(
            || client_present::run_marker(&view, &run),
            |root| client_present::root_marker(&view, root),
        );
        for line in output::marker_lines(marker) {
            output::line(&line)?;
        }
    }
    Ok(exit(&run))
}

/// How a finished run ends the process.
fn exit(run: &SummaryView) -> Exit {
    match run.state {
        SummaryState::Running { .. } | SummaryState::Written { .. } => Exit::Success,
        SummaryState::Failed { problem, .. } => match problem {
            SummaryProblem::Stopped => Exit::TurnStopped,
            SummaryProblem::Interrupted => Exit::TurnInterrupted,
            SummaryProblem::Model(_)
            | SummaryProblem::UnusableAnswer
            | SummaryProblem::NotSmaller
            | SummaryProblem::TooLong => Exit::TurnFailed,
        },
    }
}

/// Sends `mutation` and waits until its item is over or its run has begun. `None` when it waits
/// for an answer first; the question was printed.
///
/// # Errors
///
/// [`ErrorKind::Rejected`] when the master refuses the item, with its reason.
async fn enqueue(
    client: &mut Client,
    session: Q<SessionId>,
    mutation: Mutation,
    json: bool,
) -> Result<Option<(ItemId, bool)>, Error> {
    // Followed before the change is sent, so its end cannot be missed.
    let queue = Intent::OpenQueue {
        session,
        include_terminal: 0,
    };
    client.handle().intent(queue).map_err(Error::runtime)?;
    let IntentReply::Enqueued(item, replayed) = client.request(Intent::Mutate(mutation)).await?
    else {
        return Err(unexpected());
    };
    let id = *item.id.id();
    // An item that ended earlier, as after a repeated key, is not in the queue any more.
    let read = ReadRequest::GetWorkItem { session, item: id };
    let IntentReply::WorkItem(detail) = client.request(Intent::Read(read)).await? else {
        return Err(unexpected());
    };
    let mut item = detail.item;
    let mut known = None;
    while !item.state.is_over() {
        let snapshot = client.handle().snapshot();
        let row = snapshot.queue(session).and_then(|queue| queue.row(id));
        if let Some(row) = row.filter(|row| row.item.state.is_over()) {
            item = row.item.clone();
            break;
        }
        let began = |view: &SessionView| view.summaries.runs.iter().any(|run| run.item == id);
        if snapshot.session(session).is_some_and(|view| began(view)) {
            break;
        }
        if let Some(choice) = snapshot.session(session).and_then(|view| met(view, known)) {
            let fields = json.then(
                || json!({ "item": output::item(&item), "replayed": output::replayed(replayed) }),
            );
            if meet(client, session, choice, fields).await? {
                return Ok(None);
            }
            known = Some(choice);
            continue;
        }
        client.next_update().await?;
    }
    refused(&item)?;
    Ok(Some((id, output::replayed(replayed))))
}

/// Turns a refused or withdrawn item into an error.
fn refused(item: &WorkItemView) -> Result<(), Error> {
    if let Some(wording) = summary_refusal(item) {
        return Err(cli_err!(Rejected, crate::error::sentences(&wording)));
    }
    if item.state == client_state::view::ItemState::Cancelled {
        return Err(cli_err!(Rejected, "it was taken out of the queue"));
    }
    Ok(())
}

/// Prints what the model reads instead of the older messages.
///
/// # Errors
///
/// Connection and request failures; a stored text that cannot be read is [`ErrorKind::Runtime`].
pub(crate) async fn show(
    settings: &Settings,
    wanted: Option<&str>,
    session: SessionId,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let result = show_on(&mut client, master, session, json).await;
    client.shutdown().await;
    result
}

async fn show_on(
    client: &mut Client,
    master: MasterId,
    session: SessionId,
    json: bool,
) -> Result<Exit, Error> {
    let session = Q::new(master, session);
    let view = loaded_view(client, session).await?;
    let root = view.readable_root();
    let text = match root {
        Some(root) => Some(text(client, &view, root).await?),
        None => None,
    };
    let shown = root.zip(text.as_deref());
    if json {
        let root = shown.map(|(root, text)| output::context_root(&view, root, Some(text)));
        output::json_line(&json!({ "root": root }))?;
    } else if let Some((root, text)) = shown {
        for line in output::summary_lines(&view, root, text) {
            output::line(&line)?;
        }
    } else {
        output::note(client_present::no_summary())?;
    }
    Ok(Exit::Success)
}

async fn text(
    client: &mut Client,
    view: &SessionView,
    root: &ContextRootView,
) -> Result<String, Error> {
    match client_present::root_text(view, root) {
        Some(ContentView::Blob { blob, .. }) => {
            let failed = "the summary could not be read";
            stored_text(client, view.session, &blob, failed).await
        }
        Some(ContentView::Inline(text)) => Ok(text),
        None => Ok(String::new()),
    }
}

/// Undoes the summary in use, or uses an undone one again.
///
/// # Errors
///
/// [`ErrorKind::Rejected`] when there is none or a response runs; connection and request
/// failures.
pub(crate) async fn change(
    settings: &Settings,
    wanted: Option<&str>,
    (session, change): (SessionId, Change),
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let result = change_on(&mut client, Q::new(master, session), change, json).await;
    client.shutdown().await;
    result
}

async fn change_on(
    client: &mut Client,
    session: Q<SessionId>,
    change: Change,
    json: bool,
) -> Result<Exit, Error> {
    let view = loaded_view(client, session).await?;
    let (choice, seed, why) = match change {
        Change::Undo => (
            view.undo_root(),
            view.current_root().map(|root| &root.seed),
            client_present::undo_unavailable(&view),
        ),
        Change::Redo => {
            let choice = view.redo_root();
            let root = choice.and_then(|choice| view.summaries.root(choice.root?));
            let why = client_present::redo_unavailable(&view);
            (choice, root.map(|root| &root.seed), why)
        }
    };
    let (Some(choice), Some(seed)) = (choice, seed) else {
        return Err(cli_err!(Rejected, why));
    };
    let select = Mutation::SelectContextRoot {
        session,
        turn: choice.turn,
        root: choice.root,
    };
    let Some((item, replayed)) = enqueue(client, session, select, json).await? else {
        return Ok(Exit::ChoiceNeeded);
    };
    if json {
        output::json_line(&json!({
            "item": item.to_string(),
            "turn": choice.turn.to_string(),
            "root": choice.root.map(|root| root.to_string()),
            "replayed": replayed,
        }))?;
    } else {
        output::line(effect(change, seed))?;
    }
    Ok(Exit::Success)
}

const fn effect(change: Change, seed: &ContextSeed) -> &'static str {
    match change {
        Change::Undo => client_present::undo_effect(seed),
        Change::Redo => client_present::redo_effect(seed),
    }
}
