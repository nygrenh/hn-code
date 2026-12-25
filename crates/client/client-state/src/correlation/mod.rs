//! `corr → Pending`: which reply each in-flight request expects.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::BTreeMap;
use std::time::Instant;

use protocol::{Corr, Kind, SubId};

use crate::session::AheadRead;
use crate::view::IntentId;

/// Why a request was sent, which decides what its reply does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Purpose {
    Ping,
    Pair,
    Read(IntentId),
    Outbox(IntentId),
    /// A change sent once, outside the outbox, because it holds a secret.
    Direct(IntentId),
    Subscribe(SubId),
    Unsubscribe(SubId),
    /// What waits beyond the verified head of a session that catches up.
    Ahead {
        session: id_base::SessionId,
        generation: u32,
        read: AheadRead,
    },
}

/// What a reply must agree with: the identity, cursor and bounds in its request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BoundRead {
    Children(protocol::ReadChildren),
    Scripts(protocol::ReadScripts),
    Args(protocol::ReadToolArgs),
    Open(protocol::ReadOpenScript),
    Choice(protocol::ReadSummaryChoice),
    ScratchPage {
        session: id_base::SessionId,
        limit: u16,
    },
    ScratchChunk {
        session: id_base::SessionId,
        offset: u64,
        len: u32,
        stamp: Option<protocol::WireDigest>,
    },
}

impl BoundRead {
    pub(crate) fn from_body(body: &protocol::ClientBody) -> Option<Self> {
        match body {
            protocol::ClientBody::ReadChildren(read) => Some(Self::Children(*read)),
            protocol::ClientBody::ReadScripts(read) => Some(Self::Scripts(*read)),
            protocol::ClientBody::ReadToolArgs(read) => Some(Self::Args(*read)),
            protocol::ClientBody::ReadOpenScript(read) => Some(Self::Open(*read)),
            protocol::ClientBody::ReadSummaryChoice(read) => Some(Self::Choice(*read)),
            protocol::ClientBody::ListScratch(read) => Some(Self::ScratchPage {
                session: read.session_id,
                limit: read.limit,
            }),
            protocol::ClientBody::ReadScratch(read) => Some(Self::ScratchChunk {
                session: read.session_id,
                offset: read.offset,
                len: read.len,
                stamp: read.stamp,
            }),
            _ => None,
        }
    }

    pub(crate) const fn session(self) -> id_base::SessionId {
        match self {
            Self::Children(read) => read.session_id,
            Self::Scripts(read) => read.session_id,
            Self::Args(read) => read.session_id,
            Self::Open(read) => read.session_id,
            Self::Choice(read) => read.session_id,
            Self::ScratchPage { session, .. } | Self::ScratchChunk { session, .. } => session,
        }
    }

    pub(crate) fn matches(self, reply: &protocol::ServerBody) -> bool {
        match (self, reply) {
            (Self::Children(read), protocol::ServerBody::ChildrenPage(page)) => {
                let first = read.cursor.map_or(0, |cursor| cursor.next_ordinal);
                read.cursor.is_none_or(|cursor| cursor.high_water == page.total)
                    && page.rows.iter().enumerate().all(|(index, row)| {
                        matches!(row.origin, protocol::ToolOriginW::Script { parent, ordinal, .. }
                            if parent == read.parent && u32::try_from(index).ok().and_then(|index| first.checked_add(index)) == Some(ordinal))
                    })
                    && page.next.is_none_or(|cursor| cursor.session_id == read.session_id && cursor.parent == read.parent)
            }
            (Self::Scripts(read), protocol::ServerBody::ScriptsPage(page)) => {
                page.rows.iter().all(|row| {
                    row.turn_id == read.turn
                        && read.cursor.is_none_or(|cursor| {
                            cursor.after.is_none_or(|after| row.requested_seq > after)
                                && row.requested_seq <= cursor.high_water
                        })
                }) && page.next.is_none_or(|cursor| {
                    cursor.session_id == read.session_id
                        && cursor.turn == read.turn
                        && read
                            .cursor
                            .is_none_or(|request| request.high_water == cursor.high_water)
                })
            }
            (Self::Open(_), protocol::ServerBody::OpenScriptPage(_)) => true,
            (Self::Choice(read), protocol::ServerBody::SummaryChoiceInfo(info)) => {
                info.choice_id == read.choice_id
            }
            (Self::Args(read), protocol::ServerBody::ToolArgs(args)) => {
                args.of == read.of
                    && args.offset == read.offset
                    && args.data.len() <= read.len as usize
            }
            (Self::ScratchPage { limit, .. }, protocol::ServerBody::ScratchPage(page)) => {
                // A continuation after nothing would repeat the same page forever.
                page.entries.len() <= usize::from(limit)
                    && (page.next.is_none() || !page.entries.is_empty())
            }
            (
                Self::ScratchChunk {
                    offset, len, stamp, ..
                },
                protocol::ServerBody::ScratchChunk(chunk),
            ) => {
                chunk.offset == offset
                    && chunk.data.len() <= len as usize
                    && stamp.is_none_or(|stamp| stamp == chunk.stamp)
            }
            _ => false,
        }
    }
}

/// One in-flight request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Pending {
    pub(crate) expected: Kind,
    pub(crate) purpose: Purpose,
    pub(crate) deadline: Instant,
    pub(crate) bound: Option<BoundRead>,
}

/// Per-connection correlation table. A `corr` is never reused while in flight.
#[derive(Debug)]
pub(crate) struct CorrTable {
    next: u32,
    pending: BTreeMap<Corr, Pending>,
}

impl CorrTable {
    pub(crate) const fn new() -> Self {
        Self {
            next: 1,
            pending: BTreeMap::new(),
        }
    }

    /// Records a request and returns its `corr` (never 0).
    pub(crate) fn insert(&mut self, pending: Pending) -> Corr {
        let mut corr = Corr(self.next);
        while corr.0 == 0 || self.pending.contains_key(&corr) {
            corr = Corr(corr.0.wrapping_add(1));
        }
        self.next = corr.0.wrapping_add(1);
        self.pending.insert(corr, pending);
        corr
    }

    pub(crate) fn take(&mut self, corr: Corr) -> Option<Pending> {
        self.pending.remove(&corr)
    }

    /// Requests that count against `max_inflight`; pings are exempt.
    pub(crate) fn inflight(&self) -> usize {
        self.pending
            .values()
            .filter(|pending| pending.purpose != Purpose::Ping)
            .count()
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.pending.values().map(|pending| pending.deadline).min()
    }

    /// Removes and returns the requests whose deadline has passed.
    pub(crate) fn expire(&mut self, now: Instant) -> Vec<(Corr, Pending)> {
        let expired: Vec<Corr> = self
            .pending
            .iter()
            .filter(|(_, pending)| pending.deadline <= now)
            .map(|(corr, _)| *corr)
            .collect();
        expired
            .into_iter()
            .filter_map(|corr| self.pending.remove(&corr).map(|pending| (corr, pending)))
            .collect()
    }

    /// Empties the table when the connection ends and starts over.
    pub(crate) fn reset(&mut self) -> Vec<Pending> {
        self.next = 1;
        std::mem::take(&mut self.pending).into_values().collect()
    }
}
