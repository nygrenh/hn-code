//! The places of groups in line, and of the agents inside each group, with their stretches.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{collections::BTreeMap, time::Duration};

use session_runtime::{Asker, WorkAgent, WorkGroup};

use super::Rank;

/// A place in line, kept until its owner had one stretch or has no turn left.
#[derive(Debug)]
struct Seat {
    rank: Rank,
    /// How much of its stretch is used.
    used: Duration,
}

#[derive(Debug)]
struct Group {
    seat: Seat,
    agents: BTreeMap<WorkAgent, Agent>,
}

#[derive(Debug)]
struct Agent {
    seat: Seat,
    /// Turns that have not ended.
    turns: usize,
}

/// Every group with a turn that works for another agent.
#[derive(Debug, Default)]
pub(super) struct Seats(BTreeMap<WorkGroup, Group>);

impl Seat {
    const fn new(rank: Rank) -> Self {
        Self {
            rank,
            used: Duration::ZERO,
        }
    }

    /// Goes to the end of the line once the stretch is used up.
    fn step_back(&mut self, stretch: Duration, end: Rank) {
        if self.used >= stretch {
            *self = Self::new(end);
        }
    }
}

impl Seats {
    /// Adds a turn; a group or agent that has none yet joins at `end`.
    pub(super) fn add_turn(&mut self, asker: &Asker, end: Rank) {
        let group = self.0.entry(asker.group).or_insert_with(|| Group {
            seat: Seat::new(end),
            agents: BTreeMap::new(),
        });
        let agent = group.agents.entry(asker.agent).or_insert_with(|| Agent {
            seat: Seat::new(end),
            turns: 0,
        });
        agent.turns += 1;
    }

    /// Takes a turn out; the place goes with the last one.
    pub(super) fn remove_turn(&mut self, asker: &Asker) {
        let Some(group) = self.0.get_mut(&asker.group) else {
            return;
        };
        if let Some(agent) = group.agents.get_mut(&asker.agent) {
            agent.turns = agent.turns.saturating_sub(1);
            if agent.turns == 0 {
                group.agents.remove(&asker.agent);
            }
        }
        if group.agents.is_empty() {
            self.0.remove(&asker.group);
        }
    }

    /// Counts `time` with a slot.
    pub(super) fn charge(&mut self, asker: &Asker, time: Duration) {
        if let Some(group) = self.0.get_mut(&asker.group) {
            group.seat.used += time;
            if let Some(agent) = group.agents.get_mut(&asker.agent) {
                agent.seat.used += time;
            }
        }
    }

    /// The model is free after a turn of `asker`: whoever had it for a stretch steps back.
    pub(super) fn slot_left(&mut self, asker: &Asker, stretch: Duration, end: Rank) {
        if let Some(group) = self.0.get_mut(&asker.group) {
            group.seat.step_back(stretch, end);
            if let Some(agent) = group.agents.get_mut(&asker.agent) {
                agent.seat.step_back(stretch, end);
            }
        }
    }

    /// Where the group stands, then the agent inside it.
    pub(super) fn ranks(&self, asker: &Asker) -> Option<[Rank; 2]> {
        let group = self.0.get(&asker.group)?;
        let agent = group.agents.get(&asker.agent)?;
        Some([group.seat.rank, agent.seat.rank])
    }
}
