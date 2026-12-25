#![expect(
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]
use crate::prelude::*;

use catalog::{ModelServerSettings, RequestsAtOnce};
use id_base::{ServerAddress, SessionId};

use super::*;

mod groups;
mod measured;
mod random;
mod simulation;
mod world;

const PERSON: WorkOrigin = WorkOrigin::Person;
const AGENT: WorkOrigin = WorkOrigin::Agent;
const NOBODY: WorkOrigin = WorkOrigin::Nobody;
const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);

fn server(limit: Option<u16>, order: QueueOrder, revision: i64) -> ModelServer {
    let address = ServerAddress::of_url("http://localhost:1").expect("address");
    ModelServer {
        settings: ModelServerSettings {
            requests_at_once: limit.map(|limit| RequestsAtOnce::try_from(limit).expect("limit")),
            order,
            ..ModelServerSettings::for_address(&address)
        },
        address,
        revision: Revision::try_from(revision).expect("revision"),
    }
}

/// A line with a clock that only the test moves.
struct Desk {
    line: Line,
    now: Instant,
}

/// One conversation with the place of its turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Turn {
    group: u8,
    agent: u8,
    place: PlaceId,
}

fn session(n: u8) -> SessionId {
    SessionId::from_bytes([n; 16])
}

impl Turn {
    fn asker(self, origin: WorkOrigin) -> Asker {
        Asker {
            group: session(self.group).into(),
            agent: session(self.agent).into(),
            origin,
        }
    }
}

impl Desk {
    fn new(limit: Option<u16>, order: QueueOrder) -> Self {
        Self {
            line: Line::of_server(&server(limit, order, 1)),
            now: Instant::now(),
        }
    }

    /// The turn of a session that is a group of its own.
    fn alone(&mut self, n: u8) -> Turn {
        self.turn(n, n)
    }

    fn turn(&mut self, group: u8, agent: u8) -> Turn {
        Turn {
            group,
            agent,
            place: self.line.new_place(),
        }
    }

    fn join(&mut self, turn: Turn, origin: WorkOrigin) -> Ticket {
        self.line.join(turn.place, turn.asker(origin), self.now)
    }

    fn pass(&mut self, time: Duration) {
        self.now += time;
    }

    /// Lets time that passed have its effect, as any step does.
    fn settle(&mut self) {
        self.line.pass(self.now);
        self.line.start();
    }

    fn starts(&mut self, ticket: Ticket) -> bool {
        self.line.standing(ticket, self.now) == Standing::Granted
    }

    fn ahead(&mut self, ticket: Ticket) -> u32 {
        match self.line.standing(ticket, self.now) {
            Standing::Waiting { ahead, .. } => ahead,
            other => panic!("not waiting: {other:?}"),
        }
    }

    fn release(&mut self, turn: Turn) {
        self.line.release(turn.place, self.now);
    }

    fn give_up(&mut self, turn: Turn) {
        self.line.give_up(turn.place, self.now);
    }

    /// Ends the running request of `turn`, and the turn.
    fn end(&mut self, turn: Turn) {
        self.release(turn);
        self.give_up(turn);
    }
}

#[test]
fn requests_start_first_come_first_served_and_know_how_many_go_first() {
    let mut desk = Desk::new(Some(2), QueueOrder::ToEnd);
    let askers: Vec<_> = (0..5).map(|n| desk.alone(n)).collect();
    let tickets: Vec<_> = askers
        .iter()
        .map(|asker| desk.join(*asker, PERSON))
        .collect();
    assert!(desk.starts(tickets[0]) && desk.starts(tickets[1]));
    assert_eq!(
        tickets[2..]
            .iter()
            .map(|t| desk.ahead(*t))
            .collect::<Vec<_>>(),
        [1, 2, 3]
    );
    desk.release(askers[1]);
    desk.give_up(askers[1]);
    assert!(desk.starts(tickets[2]));
    assert_eq!(desk.ahead(tickets[3]), 1);
}

#[test]
fn to_the_end_keeps_the_slot_between_the_steps_of_a_turn() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let (first, second) = (desk.alone(1), desk.alone(2));
    let step = desk.join(first, PERSON);
    assert!(desk.starts(step));
    let waits = desk.join(second, PERSON);
    for _step in 0..3 {
        desk.release(first);
        desk.pass(KEEP.checked_sub(SECOND).expect("shorter"));
        assert_eq!(desk.ahead(waits), 1);
        let step = desk.join(first, PERSON);
        assert!(desk.starts(step));
    }
    desk.release(first);
    desk.give_up(first);
    assert!(desk.starts(waits), "the turn ended");
}

#[test]
fn a_long_tool_lends_the_slot_for_one_whole_turn_and_the_place_stays_first() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let (first, second, third) = (desk.alone(1), desk.alone(2), desk.alone(3));
    let step = desk.join(first, PERSON);
    assert!(desk.starts(step));
    let (borrows, waits) = (desk.join(second, PERSON), desk.join(third, PERSON));
    desk.release(first);
    let Standing::Waiting { lent_at, .. } = desk.line.standing(borrows, desk.now) else {
        panic!("the slot is kept");
    };
    assert_eq!(lent_at, Some(desk.now + KEEP));
    desk.pass(KEEP);
    assert!(desk.starts(borrows));
    let back = desk.join(first, PERSON);
    assert_eq!(desk.ahead(back), 1);
    desk.release(second);
    assert_eq!(desk.ahead(back), 1, "the borrower's turn is not over");
    let borrows = desk.join(second, PERSON);
    assert!(desk.starts(borrows));
    desk.end(second);
    assert!(desk.starts(back));
    assert_eq!(desk.ahead(waits), 1);
}

#[test]
fn a_wait_gives_the_place_up_at_once() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let (first, second) = (desk.alone(1), desk.alone(2));
    let step = desk.join(first, PERSON);
    assert!(desk.starts(step));
    let waits = desk.join(second, PERSON);
    desk.release(first);
    desk.give_up(first);
    assert!(desk.starts(waits));
    let back = desk.join(first, PERSON);
    desk.release(second);
    assert_eq!(desk.ahead(back), 1, "the other turn has the place now");
}

#[test]
fn take_turns_queues_again_before_every_step() {
    let mut desk = Desk::new(Some(1), QueueOrder::TakeTurns);
    let (first, second) = (desk.alone(1), desk.alone(2));
    let step = desk.join(first, PERSON);
    assert!(desk.starts(step));
    let other = desk.join(second, PERSON);
    desk.release(first);
    let next = desk.join(first, PERSON);
    assert!(desk.starts(other));
    assert_eq!(desk.ahead(next), 1);
    desk.release(second);
    assert!(desk.starts(next));
}

#[test]
fn titles_go_last_but_are_not_starved() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let titled = desk.alone(0);
    let mut runs = desk.alone(1);
    let first = desk.join(runs, PERSON);
    assert!(desk.starts(first));
    let title = desk.join(titled, NOBODY);
    let mut turns = 0_u8;
    // Every turn takes a minute, and the next one always waits already.
    loop {
        let next = desk.alone(turns + 2);
        let waits = desk.join(next, PERSON);
        desk.pass(Duration::from_secs(60));
        desk.release(runs);
        desk.give_up(runs);
        turns += 1;
        assert!(turns < 20, "the title starves");
        if desk.starts(title) {
            break;
        }
        assert!(desk.starts(waits));
        runs = next;
    }
    assert_eq!(turns, 5, "people first, for one stretch");
}

#[test]
fn a_title_does_not_use_or_keep_the_place_of_its_session() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let (session, other) = (desk.alone(1), desk.alone(2));
    let title = desk.join(session, NOBODY);
    assert!(desk.starts(title));
    let waits = desk.join(other, PERSON);
    desk.release(session);
    assert!(desk.starts(waits));
}

#[test]
fn a_new_limit_holds_at_once_and_interrupts_nothing() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let askers: Vec<_> = (0..4).map(|n| desk.alone(n)).collect();
    let tickets: Vec<_> = askers
        .iter()
        .map(|asker| desk.join(*asker, PERSON))
        .collect();
    assert!(desk.starts(tickets[0]));
    desk.line
        .configure(&server(Some(3), QueueOrder::ToEnd, 2), desk.now);
    assert!(desk.starts(tickets[1]) && desk.starts(tickets[2]));
    desk.line
        .configure(&server(Some(1), QueueOrder::ToEnd, 3), desk.now);
    assert_eq!(desk.line.running, 3);
    assert_eq!(desk.ahead(tickets[3]), 3);
    desk.line
        .configure(&server(None, QueueOrder::ToEnd, 2), desk.now);
    assert_eq!(
        desk.ahead(tickets[3]),
        3,
        "an older revision changes nothing"
    );
    desk.line
        .configure(&server(None, QueueOrder::ToEnd, 4), desk.now);
    assert!(desk.starts(tickets[3]));
}

#[test]
fn a_change_to_take_turns_frees_the_kept_slot() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let (first, second) = (desk.alone(1), desk.alone(2));
    let step = desk.join(first, PERSON);
    assert!(desk.starts(step));
    let waits = desk.join(second, PERSON);
    desk.release(first);
    assert_eq!(desk.ahead(waits), 1);
    desk.line
        .configure(&server(Some(1), QueueOrder::TakeTurns, 2), desk.now);
    assert!(desk.starts(waits));
}

#[test]
fn a_request_can_leave_while_it_waits_and_after_it_was_granted() {
    let mut desk = Desk::new(Some(1), QueueOrder::TakeTurns);
    let askers: Vec<_> = (0..4).map(|n| desk.alone(n)).collect();
    let tickets: Vec<_> = askers
        .iter()
        .map(|asker| desk.join(*asker, PERSON))
        .collect();
    // The first is granted but never picked up.
    desk.line.withdraw(tickets[1], desk.now);
    assert_eq!(desk.ahead(tickets[3]), 2);
    desk.line.withdraw(tickets[0], desk.now);
    assert!(desk.starts(tickets[2]));
    assert_eq!(desk.line.running, 1);
}

#[test]
fn a_closed_line_starts_nothing() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let (first, second) = (desk.alone(1), desk.alone(2));
    let step = desk.join(first, PERSON);
    assert!(desk.starts(step));
    let waits = desk.join(second, PERSON);
    desk.line.close();
    desk.release(first);
    desk.give_up(first);
    assert_eq!(desk.line.standing(waits, desk.now), Standing::Closed);
}
