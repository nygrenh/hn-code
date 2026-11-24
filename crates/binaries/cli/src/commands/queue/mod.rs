//! `tau queue`: list or follow a session's queue, and revision-checked edits.
//!
//! An edit without `--revision` reads the item's current revision first. A
//! stale revision fails with exit 12 unless `--rebase` re-issues the edit.
use crate::prelude::*;

use client_runtime::RuntimeEvent;
use client_runtime::re_exports::MasterId;
use client_state::re_exports::{ItemId, SessionId};
use client_state::view::{
    ClientEvent, Delivery, Intent, IntentId, IntentReply, Mutation, OutboxPersistence, OutboxRow,
    ProvisionalItem, Q, QueueEntry, QueueMove, QueueView, ReadRequest, WorkItemView,
};
use serde_json::{Value, json};

use super::turns::message_text;
use super::{connect, unexpected};
use crate::args::{
    QueueArgs, QueueCancel, QueueCommand, QueueEdit, QueueLs, QueueMoveArgs, QueueSteer,
};
use crate::client::{Client, Update};
use crate::config::Settings;
use crate::output;

/// Runs `tau queue …`.
///
/// # Errors
///
/// [`ErrorKind::Usage`] for a missing session or empty message; connection
/// and request failures; [`ErrorKind::Conflict`] for a stale revision.
pub(crate) async fn run(
    settings: &Settings,
    wanted: Option<&str>,
    args: QueueArgs,
    json: bool,
) -> Result<Exit, Error> {
    let command = args.command.unwrap_or(QueueCommand::Ls(args.list));
    let markdown = match &command {
        QueueCommand::Edit(edit) => Some(message_text(edit.text.clone()).await?),
        _ => None,
    };
    let (mut client, master) = connect(settings, wanted).await?;
    let result = match command {
        QueueCommand::Ls(list) => list_on(&mut client, master, list, json).await,
        QueueCommand::Move(args) => move_on(&mut client, master, args, json).await,
        QueueCommand::Edit(args) => {
            edit_on(
                &mut client,
                master,
                args,
                markdown.unwrap_or_default(),
                json,
            )
            .await
        }
        QueueCommand::Cancel(args) => cancel_on(&mut client, master, args, json).await,
        QueueCommand::Steer(args) => steer_on(&mut client, master, args, json).await,
    };
    client.shutdown().await;
    result
}

async fn list_on(
    client: &mut Client,
    master: MasterId,
    args: QueueLs,
    json: bool,
) -> Result<Exit, Error> {
    let session = args
        .session
        .ok_or_else(|| cli_err!(Usage, "name the session: tau queue <SESSION>"))?;
    let session = Q::new(master, session);
    if args.follow {
        return follow(client, session, args.finished, json).await;
    }
    let read = ReadRequest::ListQueue {
        session,
        include_terminal: args.finished,
    };
    let IntentReply::Queue {
        items,
        change_seq,
        complete,
    } = client.request(Intent::Read(read)).await?
    else {
        return Err(unexpected());
    };
    if json {
        let items: Vec<_> = items.iter().map(output::item).collect();
        output::json_line(&json!({
            "items": items,
            "change_seq": change_seq,
            "complete": complete,
        }))?;
    } else {
        for item in &items {
            output::line(&item_text(item))?;
        }
        if !complete {
            output::line("… more items; follow the queue with --follow")?;
        }
    }
    Ok(Exit::Success)
}

/// One text row of a queue item.
pub(crate) fn item_text(item: &WorkItemView) -> String {
    let steer = if item.delivery == Some(Delivery::Steer) {
        "  [steer]"
    } else {
        ""
    };
    format!(
        "{}  {:<10} {:>3}  {:<11} {:<15} rev {}  {}{steer}",
        item.id.id(),
        item.lane.to_string(),
        item.position,
        item.state.to_string(),
        item.kind.to_string(),
        item.revision,
        item.preview
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Prints the queue after every change until Ctrl-C.
async fn follow(
    client: &mut Client,
    session: Q<SessionId>,
    finished: u16,
    json: bool,
) -> Result<Exit, Error> {
    let open = Intent::OpenQueue {
        session,
        include_terminal: finished,
    };
    client.handle().intent(open).map_err(Error::runtime)?;
    let mut shown: Option<QueueView> = None;
    loop {
        let snapshot = client.handle().snapshot();
        if let Some(view) = snapshot.queue(session)
            && view.loaded
            && shown.as_ref() != Some(view.as_ref())
        {
            let outbox = snapshot
                .master(session.master())
                .map_or(&[][..], |master| master.outbox());
            print_view(view, outbox, json)?;
            shown = Some(view.as_ref().clone());
        }
        if let Update::Event(event) = client.next_update().await?
            && let RuntimeEvent::Client(ClientEvent::SessionGone { session: gone }) = *event
            && gone == session
        {
            return Err(cli_err!(Rejected, "the master ended the session"));
        }
    }
}

fn print_view(view: &QueueView, outbox: &[OutboxRow], json: bool) -> Result<(), Error> {
    if json {
        let lanes: Vec<Value> = view
            .lanes
            .iter()
            .map(|lane| {
                let entries: Vec<Value> = lane
                    .entries
                    .iter()
                    .map(|entry| match entry {
                        QueueEntry::Item(row) => json!({
                            "item": output::item(&row.item),
                            "settled": row.is_settled(),
                        }),
                        QueueEntry::Provisional(provisional) => json!({
                            "provisional": {
                                "intent": provisional.intent.get(),
                                "preview": provisional.preview,
                                "saved": saved(provisional.intent, outbox),
                            }
                        }),
                        _ => json!({}),
                    })
                    .collect();
                json!({
                    "lane": lane.kind.to_string(),
                    "key": lane.key,
                    "entries": entries,
                })
            })
            .collect();
        return output::json_line(&json!({ "change_seq": view.change_seq, "lanes": lanes }));
    }
    output::line(&format!("── queue at change {} ──", view.change_seq))?;
    for item in view.items() {
        output::line(&item_text(item))?;
    }
    for lane in &view.lanes {
        for entry in &lane.entries {
            if let QueueEntry::Provisional(provisional) = entry {
                let saved = saved(provisional.intent, outbox);
                output::line(&provisional_text(provisional, saved))?;
            }
        }
    }
    Ok(())
}

/// Whether the outbox keeps `intent` past this process; unknown intents count as saved.
pub(crate) fn saved(intent: IntentId, outbox: &[OutboxRow]) -> bool {
    !outbox
        .iter()
        .any(|row| row.intent == intent && row.persistence == OutboxPersistence::MemoryOnly)
}

/// One text row of a change the master has not confirmed yet.
pub(crate) fn provisional_text(provisional: &ProvisionalItem, saved: bool) -> String {
    let marker = if saved { "" } else { "  [not saved]" };
    format!(
        "pending  {}{marker}",
        provisional
            .preview
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    )
}

/// The item's current revision: `given`, else read from the master.
async fn revision(
    client: &mut Client,
    session: Q<SessionId>,
    item: ItemId,
    given: Option<u32>,
) -> Result<u32, Error> {
    if let Some(revision) = given {
        return Ok(revision);
    }
    let read = ReadRequest::ListQueue {
        session,
        include_terminal: 0,
    };
    let IntentReply::Queue { items, .. } = client.request(Intent::Read(read)).await? else {
        return Err(unexpected());
    };
    items
        .iter()
        .find(|found| *found.id.id() == item)
        .map(|found| found.revision)
        .ok_or_else(|| cli_err!(Rejected, "the item is not queued in this session"))
}

async fn edit(client: &mut Client, mutation: Mutation, json: bool) -> Result<Exit, Error> {
    let IntentReply::QueueItemEdited(item, replayed) =
        client.request(Intent::Mutate(mutation)).await?
    else {
        return Err(unexpected());
    };
    if json {
        output::json_line(
            &json!({ "item": output::item(&item), "replayed": output::replayed(replayed) }),
        )?;
    } else {
        output::line(&item_text(&item))?;
    }
    Ok(Exit::Success)
}

async fn move_on(
    client: &mut Client,
    master: MasterId,
    args: QueueMoveArgs,
    json: bool,
) -> Result<Exit, Error> {
    let session = Q::new(master, args.session);
    let to = match (args.head, args.tail, args.before, args.after) {
        (true, ..) => QueueMove::Head,
        (_, true, ..) => QueueMove::Tail,
        (_, _, Some(anchor), _) => QueueMove::Before(anchor),
        (_, _, _, Some(anchor)) => QueueMove::After(anchor),
        _ => {
            return Err(cli_err!(
                Usage,
                "say where: --head, --tail, --before or --after"
            ));
        }
    };
    let expected_revision = revision(client, session, args.item, args.revision).await?;
    let mutation = Mutation::MoveQueueItem {
        session,
        item: args.item,
        expected_revision,
        to,
    };
    edit(client, mutation, json).await
}

async fn edit_on(
    client: &mut Client,
    master: MasterId,
    args: QueueEdit,
    markdown: String,
    json: bool,
) -> Result<Exit, Error> {
    let session = Q::new(master, args.session);
    let expected_revision = revision(client, session, args.item, args.revision).await?;
    let mutation = Mutation::ReplaceQueueItem {
        session,
        item: args.item,
        expected_revision,
        markdown,
    };
    edit(client, mutation, json).await
}

async fn cancel_on(
    client: &mut Client,
    master: MasterId,
    args: QueueCancel,
    json: bool,
) -> Result<Exit, Error> {
    let mutation = Mutation::CancelQueueItem {
        session: Q::new(master, args.session),
        item: args.item,
        expected_revision: args.revision,
    };
    edit(client, mutation, json).await
}

async fn steer_on(
    client: &mut Client,
    master: MasterId,
    args: QueueSteer,
    json: bool,
) -> Result<Exit, Error> {
    let session = Q::new(master, args.session);
    let expected_revision = revision(client, session, args.item, args.revision).await?;
    let delivery = if args.off {
        Delivery::NextTurn
    } else {
        Delivery::Steer
    };
    let mutation = Mutation::SetQueueItemOptions {
        session,
        item: args.item,
        expected_revision,
        delivery: Some(delivery),
        overrides: None,
    };
    edit(client, mutation, json).await
}
