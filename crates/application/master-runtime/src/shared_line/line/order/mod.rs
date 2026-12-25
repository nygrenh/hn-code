//! Who goes next: one comparison of [`Position`]s.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use catalog::QueueOrder;
use session_runtime::WorkOrigin;

use super::{Line, Rank, Ticket};

/// What goes before what; a lower class goes first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Class {
    /// First in line when persons had the model for long enough.
    Owed,
    /// A person's own message; with `take_turns`, everything.
    First,
    /// Work for agents, by group, and work that nobody waits for.
    InLine,
}

/// Where a waiting request stands among the others; the lowest starts next.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Position {
    class: Class,
    /// Of the group, the agent and the turn.
    ranks: [Rank; 3],
    pub(super) ticket: Ticket,
}

impl Line {
    /// Positions of all waiting requests, in no order.
    pub(super) fn positions(&self) -> impl Iterator<Item = Position> {
        let owed = self.owed();
        self.waiting.iter().map(move |ticket| {
            let position = self.position(*ticket);
            match owed {
                Some(owed) if owed.ticket == *ticket => owed,
                _ => position,
            }
        })
    }

    /// The first in line, if persons had the model a stretch longer than those who wait there.
    /// Without this a steady flow of messages would keep every agent waiting for ever.
    fn owed(&self) -> Option<Position> {
        if self.persons_lead < self.switch.stretch() {
            return None;
        }
        let waiting = self.waiting.iter().map(|ticket| self.position(*ticket));
        let first = waiting.filter(|other| other.class == Class::InLine).min()?;
        Some(Position {
            class: Class::Owed,
            ..first
        })
    }

    fn position(&self, ticket: Ticket) -> Position {
        let turn = self.turns.get(&ticket.place);
        let (class, ranks) = match (self.order, turn) {
            (QueueOrder::TakeTurns, _) | (QueueOrder::ToEnd, None) => {
                (Class::First, [ticket.rank; 3])
            }
            (QueueOrder::ToEnd, Some(turn)) => {
                let alone = [turn.rank; 3];
                match turn.asker.origin {
                    WorkOrigin::Person => (Class::First, alone),
                    WorkOrigin::Nobody => (Class::InLine, alone),
                    WorkOrigin::Agent => {
                        let seat = self.seats.ranks(&turn.asker);
                        let ranks = seat.map_or(alone, |[group, agent]| [group, agent, turn.rank]);
                        (Class::InLine, ranks)
                    }
                }
            }
        };
        Position {
            class,
            ranks,
            ticket,
        }
    }
}
