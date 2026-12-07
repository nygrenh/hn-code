//! Arguments of `hn-code queue`.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::{ArgGroup, Args, Subcommand};
use client_state::re_exports::{ItemId, SessionId};

/// `hn-code queue <session>` lists; a subcommand edits.
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
pub(crate) struct QueueArgs {
    #[command(subcommand)]
    pub(crate) command: Option<QueueCommand>,
    #[command(flatten)]
    pub(crate) list: QueueLs,
}

#[derive(Debug, Subcommand)]
pub(crate) enum QueueCommand {
    /// List the queue (same as `hn-code queue <session>`).
    Ls(QueueLs),
    /// Move a queued item within its lane.
    Move(QueueMoveArgs),
    /// Replace a queued turn's message.
    Edit(QueueEdit),
    /// Cancel a queued item.
    Cancel(QueueCancel),
    /// Turn steering on or off for a queued turn.
    Steer(QueueSteer),
}

#[derive(Debug, Args)]
pub(crate) struct QueueLs {
    /// The session.
    #[arg(required = true)]
    pub(crate) session: Option<SessionId>,
    /// Keep printing the queue as it changes, until Ctrl-C.
    #[arg(long)]
    pub(crate) follow: bool,
    /// Recent finished items to include, 0 to 64.
    #[arg(long, default_value = "0", value_parser = clap::value_parser!(u16).range(0..=64))]
    pub(crate) finished: u16,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("to").required(true).args(["head", "tail", "before", "after"])))]
pub(crate) struct QueueMoveArgs {
    /// The session.
    pub(crate) session: SessionId,
    /// The item.
    pub(crate) item: ItemId,
    /// First in the lane.
    #[arg(long)]
    pub(crate) head: bool,
    /// Last in the lane.
    #[arg(long)]
    pub(crate) tail: bool,
    /// Just before this item of the same lane.
    #[arg(long, value_name = "ITEM")]
    pub(crate) before: Option<ItemId>,
    /// Just after this item of the same lane.
    #[arg(long, value_name = "ITEM")]
    pub(crate) after: Option<ItemId>,
    /// The item revision the edit is made against; read from the master when omitted.
    #[arg(long)]
    pub(crate) revision: Option<u32>,
}

#[derive(Debug, Args)]
pub(crate) struct QueueEdit {
    /// The session.
    pub(crate) session: SessionId,
    /// The item.
    pub(crate) item: ItemId,
    /// New message text; read from stdin when omitted or `-`.
    pub(crate) text: Option<String>,
    /// The item revision the edit is made against; read from the master when omitted.
    #[arg(long)]
    pub(crate) revision: Option<u32>,
}

#[derive(Debug, Args)]
pub(crate) struct QueueCancel {
    /// The session.
    pub(crate) session: SessionId,
    /// The item.
    pub(crate) item: ItemId,
    /// Cancel only if the item is still at this revision.
    #[arg(long)]
    pub(crate) revision: Option<u32>,
}

#[derive(Debug, Args)]
pub(crate) struct QueueSteer {
    /// The session.
    pub(crate) session: SessionId,
    /// The item.
    pub(crate) item: ItemId,
    /// Queue it as the next turn again instead of steering.
    #[arg(long)]
    pub(crate) off: bool,
    /// The item revision the edit is made against; read from the master when omitted.
    #[arg(long)]
    pub(crate) revision: Option<u32>,
}
