//! Groups, agents and persons that work at one server with a made-up cost of a switch.
use crate::prelude::*;

use std::collections::VecDeque;

use super::*;

/// Small and the same on every machine; good enough to vary a test.
pub(super) struct Random(u64);

impl Random {
    pub(super) const fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(2).wrapping_add(1))
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    pub(super) fn secs(&mut self, from: u64, to: u64) -> Duration {
        Duration::from_secs(from + self.next() % (to - from + 1))
    }

    pub(super) fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

/// What the work is like.
#[derive(Clone, Copy, Debug)]
pub(super) struct Load {
    pub(super) slots: u16,
    pub(super) groups: u8,
    pub(super) agents: u8,
    /// Seconds that a change of conversations costs.
    pub(super) switch: u64,
    /// The longest request of an agent, in seconds.
    pub(super) longest: u64,
    /// Requests of a turn at most, with tools between them.
    pub(super) requests: u64,
    /// The mean time between two messages of a person, in seconds.
    pub(super) message_every: u64,
    /// Titles that are asked for at the start.
    pub(super) titles: u8,
    /// Whether every agent is a session that a person writes to, as before there were groups.
    pub(super) as_sessions: bool,
}

/// What a run led to.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Outcome {
    pub(super) lost: Duration,
    pub(super) worked: Duration,
    /// The longest time a group waited while it had work.
    pub(super) group_wait: Duration,
    pub(super) person_wait: Duration,
    pub(super) title_wait: Duration,
    /// The longest time that one turn had a slot.
    pub(super) turn: Duration,
    /// The longest stretch in effect at any time.
    pub(super) stretch: Duration,
}

#[derive(Clone, Copy, Debug)]
enum State {
    Rests,
    Waits(Ticket),
    Runs(Instant),
    Tool(Instant),
}

struct Worker {
    turn: Turn,
    origin: WorkOrigin,
    state: State,
    requests: u64,
    /// Since when it waits for its first request.
    since: Instant,
    slot_since: Instant,
    /// When its last request ended.
    released: Option<Instant>,
}

struct World {
    desk: Desk,
    load: Load,
    random: Random,
    workers: Vec<Worker>,
    /// Conversations in the memory of the server, newest first.
    memory: VecDeque<u8>,
    /// Since when each group waits without a slot.
    waits: Vec<Option<Instant>>,
    next_message: Instant,
    next_person: u8,
    outcome: Outcome,
}

const FIRST_PERSON: u8 = 200;
const FIRST_TITLE: u8 = 180;

pub(super) fn run(load: Load, seed: u64, time: Duration) -> Outcome {
    let desk = Desk::new(Some(load.slots), QueueOrder::ToEnd);
    let start = desk.now;
    let mut world = World {
        desk,
        load,
        random: Random::new(seed),
        workers: Vec::new(),
        memory: VecDeque::new(),
        waits: vec![None; usize::from(load.groups)],
        next_message: start,
        next_person: FIRST_PERSON,
        outcome: Outcome::default(),
    };
    world.next_message = start + world.pause();
    for agent in 0..load.agents {
        for group in 0..load.groups {
            world.ask(group, group * load.agents + agent, AGENT);
        }
    }
    for title in 0..load.titles {
        world.ask(FIRST_TITLE + title, FIRST_TITLE + title, NOBODY);
    }
    while world.desk.now < start + time {
        world.start_requests();
        world.note_waits();
        world.step();
    }
    world.outcome
}

impl World {
    /// The time to the next message, between a tenth and twice the mean.
    fn pause(&mut self) -> Duration {
        let mean = self.load.message_every;
        self.random.secs(mean / 10, mean * 19 / 10)
    }

    fn ask(&mut self, group: u8, agent: u8, origin: WorkOrigin) {
        let single = self.load.as_sessions && origin == AGENT;
        let turn = self.desk.turn(if single { agent } else { group }, agent);
        let origin = if single { PERSON } else { origin };
        let ticket = self.desk.join(turn, origin);
        let requests = match origin {
            WorkOrigin::Nobody => 1,
            _ => 1 + self.random.next() % self.load.requests,
        };
        self.workers.push(Worker {
            turn,
            origin,
            state: State::Waits(ticket),
            requests,
            since: self.desk.now,
            slot_since: self.desk.now,
            released: None,
        });
    }

    fn is_agent(&self, turn: Turn) -> bool {
        turn.agent < self.load.groups * self.load.agents
    }

    fn start_requests(&mut self) {
        // A kept slot may be over by now.
        self.desk.settle();
        for at in 0..self.workers.len() {
            let State::Waits(ticket) = self.workers[at].state else {
                continue;
            };
            // Asking only for a granted one keeps a long line fast.
            if !self.desk.line.granted.contains(&ticket) {
                continue;
            }
            assert!(self.desk.starts(ticket));
            let now = self.desk.now;
            let turn = self.workers[at].turn;
            let waited = now - self.workers[at].since;
            if turn.agent >= FIRST_PERSON {
                self.outcome.person_wait = self.outcome.person_wait.max(waited);
            } else if turn.agent >= FIRST_TITLE {
                self.outcome.title_wait = self.outcome.title_wait.max(waited);
            }
            let cost = self.switch_to(turn.agent);
            let longest = if self.is_agent(turn) {
                self.load.longest
            } else {
                90
            };
            let works = self.random.secs(20.min(longest), longest);
            self.desk.line.sent(turn.place, now);
            // The answer begins two seconds after the prompt was read.
            self.desk.line.answered(turn.place, now + cost + 2 * SECOND);
            self.outcome.lost += cost;
            self.outcome.worked += works;
            let worker = &mut self.workers[at];
            if worker
                .released
                .is_none_or(|released| now >= released + KEEP)
            {
                worker.slot_since = now;
            }
            worker.state = State::Runs(now + cost + works);
        }
    }

    fn switch_to(&mut self, agent: u8) -> Duration {
        let known = self.memory.iter().position(|known| *known == agent);
        if let Some(known) = known {
            self.memory.remove(known);
        }
        self.memory.push_front(agent);
        self.memory.truncate(self.load.slots.into());
        match known {
            Some(_) => Duration::ZERO,
            None => Duration::from_secs(self.load.switch),
        }
    }

    /// Measures how long each group has work and no slot.
    fn note_waits(&mut self) {
        let now = self.desk.now;
        let stretch = self.desk.line.switch.stretch();
        self.outcome.stretch = self.outcome.stretch.max(stretch);
        for group in 0..self.load.groups {
            let of_group = |worker: &&Worker| {
                let agent = worker.turn.agent;
                self.is_agent(worker.turn) && agent / self.load.agents == group
            };
            let mut own = self.workers.iter().filter(of_group);
            let works = own
                .clone()
                .any(|worker| matches!(worker.state, State::Runs(_)));
            let waits = !works && own.any(|worker| matches!(worker.state, State::Waits(_)));
            let since = &mut self.waits[usize::from(group)];
            if let Some(since) = *since {
                self.outcome.group_wait = self.outcome.group_wait.max(now - since);
            }
            *since = waits.then(|| since.unwrap_or(now));
        }
    }

    /// Goes to the next thing that happens.
    fn step(&mut self) {
        let ends = self.workers.iter().filter_map(|worker| match worker.state {
            State::Runs(until) | State::Tool(until) => Some(until),
            State::Rests | State::Waits(_) => None,
        });
        let lent = self.workers.iter().find_map(|worker| match worker.state {
            State::Waits(ticket) => Some(ticket),
            _ => None,
        });
        let lent = lent.and_then(
            |ticket| match self.desk.line.standing(ticket, self.desk.now) {
                Standing::Waiting { lent_at, .. } => lent_at,
                other => panic!("every start was picked up: {other:?}"),
            },
        );
        let next = ends.chain(lent).chain([self.next_message]).min();
        self.desk.now = next.expect("messages never end");
        if self.next_message <= self.desk.now {
            self.ask(self.next_person, self.next_person, PERSON);
            // A few conversations that a person goes back to.
            self.next_person = FIRST_PERSON + (self.next_person + 1 - FIRST_PERSON) % 50;
            self.next_message = self.desk.now + self.pause();
        }
        for at in (0..self.workers.len()).rev() {
            match self.workers[at].state {
                State::Runs(until) if until <= self.desk.now => self.end_request(at),
                State::Tool(until) if until <= self.desk.now => {
                    let Worker { turn, origin, .. } = self.workers[at];
                    let ticket = self.desk.join(turn, origin);
                    let worker = &mut self.workers[at];
                    worker.since = self.desk.now;
                    worker.state = State::Waits(ticket);
                }
                _ => {}
            }
        }
    }

    fn end_request(&mut self, at: usize) {
        let now = self.desk.now;
        self.outcome.turn = self
            .outcome
            .turn
            .max(now - self.workers[at].slot_since + KEEP);
        self.workers[at].requests -= 1;
        let turn = self.workers[at].turn;
        if self.workers[at].requests > 0 {
            // Every fourth tool runs long.
            let long = self.random.chance(25);
            let tool = self.random.secs(1, if long { 300 } else { 9 });
            self.desk.release(turn);
            self.workers[at].released = Some(now);
            self.workers[at].state = State::Tool(now + tool);
            return;
        }
        if self.is_agent(turn) {
            self.after_turn(at);
        } else {
            self.workers.swap_remove(at);
        }
        self.desk.end(turn);
    }

    /// The agent goes on, or waits until another agent of its group ended a turn.
    fn after_turn(&mut self, at: usize) {
        let agent = self.workers[at].turn.agent;
        let group = agent / self.load.agents;
        let mut resting = Vec::new();
        for (other, worker) in self.workers.iter().enumerate() {
            let same = self.is_agent(worker.turn) && worker.turn.agent / self.load.agents == group;
            if same && other != at && matches!(worker.state, State::Rests) {
                resting.push(worker.turn.agent);
            }
        }
        let others_work = resting.len() + 1 < usize::from(self.load.agents);
        let rests = others_work && self.random.chance(30);
        self.workers[at].state = State::Rests;
        if !rests {
            resting.push(agent);
        }
        for agent in resting {
            self.workers.retain(|worker| {
                worker.turn.agent != agent || !matches!(worker.state, State::Rests)
            });
            self.ask(group, agent, AGENT);
        }
    }
}
