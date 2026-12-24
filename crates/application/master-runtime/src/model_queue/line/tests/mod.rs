#![expect(
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]
use crate::prelude::*;

use catalog::{ModelServerSettings, RequestsAtOnce};
use id_base::{ServerAddress, SessionId};
use proptest::prelude::*;

use super::*;

const PERSON: WaitedForBy = WaitedForBy::Person;
const NOBODY: WaitedForBy = WaitedForBy::Nobody;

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

/// One session with its place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Asker {
    family: ModelFamily,
    place: PlaceId,
}

impl Desk {
    fn new(limit: Option<u16>, order: QueueOrder) -> Self {
        Self {
            line: Line::new(&server(limit, order, 1)),
            now: Instant::now(),
        }
    }

    fn asker(&mut self, n: u8) -> Asker {
        Asker {
            family: ModelFamily::from(SessionId::from_bytes([n; 16])),
            place: self.line.new_place(),
        }
    }

    fn join(&mut self, asker: Asker, who: WaitedForBy) -> Ticket {
        self.line.join(asker.place, asker.family, who, self.now)
    }

    fn pass(&mut self, time: Duration) {
        self.now += time;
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

    fn release(&mut self, asker: Asker) {
        self.line.release(Some(asker.family), self.now);
    }

    fn give_up(&mut self, asker: Asker) {
        self.line.give_up(asker.place, asker.family, self.now);
    }
}

const SECOND: Duration = Duration::from_secs(1);

#[test]
fn requests_start_first_come_first_served_and_know_how_many_go_first() {
    let mut desk = Desk::new(Some(2), QueueOrder::ToEnd);
    let askers: Vec<_> = (0..5).map(|n| desk.asker(n)).collect();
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
    let (first, second) = (desk.asker(1), desk.asker(2));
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
fn a_long_tool_lends_the_slot_and_the_place_stays_first() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let (first, second, third) = (desk.asker(1), desk.asker(2), desk.asker(3));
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
    assert_eq!(desk.ahead(back), 1, "a running request is not interrupted");
    // The borrower's own place does not hold off the one that came before it.
    desk.release(second);
    assert!(desk.starts(back));
    assert_eq!(
        desk.ahead(waits),
        2,
        "the turn that runs and the borrower's"
    );
}

#[test]
fn a_wait_gives_the_place_up_at_once() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let (first, second) = (desk.asker(1), desk.asker(2));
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
fn a_family_keeps_its_place_until_its_last_member_gives_it_up() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let (turn, other) = (desk.asker(1), desk.asker(2));
    let summary = Asker {
        place: desk.line.new_place(),
        ..turn
    };
    let step = desk.join(turn, PERSON);
    assert!(desk.starts(step));
    let waits = desk.join(other, PERSON);
    let writes = desk.join(summary, PERSON);
    desk.release(turn);
    assert!(
        desk.starts(writes),
        "a summary has the place of its session"
    );
    desk.release(summary);
    desk.give_up(summary);
    assert_eq!(desk.ahead(waits), 1);
    desk.give_up(turn);
    assert!(desk.starts(waits));
}

#[test]
fn take_turns_queues_again_before_every_step() {
    let mut desk = Desk::new(Some(1), QueueOrder::TakeTurns);
    let (first, second) = (desk.asker(1), desk.asker(2));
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
    let titled = desk.asker(0);
    let mut runs = desk.asker(1);
    let first = desk.join(runs, PERSON);
    assert!(desk.starts(first));
    let title = desk.join(titled, NOBODY);
    let mut turns = 0_u8;
    // Every turn takes a minute, and the next one always waits already.
    loop {
        let next = desk.asker(turns + 2);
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
    assert_eq!(turns, 6, "people first, for five minutes");
}

#[test]
fn a_title_does_not_use_or_keep_the_place_of_its_session() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let (session, other) = (desk.asker(1), desk.asker(2));
    let title = desk.join(session, NOBODY);
    assert!(desk.starts(title));
    let waits = desk.join(other, PERSON);
    desk.line.release(None, desk.now);
    assert!(desk.starts(waits));
}

#[test]
fn a_new_limit_holds_at_once_and_interrupts_nothing() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let askers: Vec<_> = (0..4).map(|n| desk.asker(n)).collect();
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
    let (first, second) = (desk.asker(1), desk.asker(2));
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
    let askers: Vec<_> = (0..4).map(|n| desk.asker(n)).collect();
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
    let (first, second) = (desk.asker(1), desk.asker(2));
    let step = desk.join(first, PERSON);
    assert!(desk.starts(step));
    let waits = desk.join(second, PERSON);
    desk.line.close();
    desk.release(first);
    desk.give_up(first);
    assert_eq!(desk.line.standing(waits, desk.now), Standing::Closed);
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Join(u8, bool),
    PickUp(u8),
    Release(u8),
    GiveUp(u8),
    Withdraw(u8),
    Pass(u8),
    Limit(u8),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        (0..6_u8, any::<bool>()).prop_map(|(n, person)| Step::Join(n, person)),
        any::<u8>().prop_map(Step::PickUp),
        any::<u8>().prop_map(Step::Release),
        (0..6_u8).prop_map(Step::GiveUp),
        any::<u8>().prop_map(Step::Withdraw),
        (0..12_u8).prop_map(Step::Pass),
        (1..4_u8).prop_map(Step::Limit),
    ]
}

fn pick<T>(items: &mut Vec<T>, n: u8) -> Option<T> {
    let at = usize::from(n).checked_rem(items.len())?;
    Some(items.remove(at))
}

proptest! {
    #[test]
    fn no_slot_is_lost_or_given_twice(
        steps in proptest::collection::vec(step(), 1..80),
        to_end in any::<bool>(),
    ) {
        let order = if to_end { QueueOrder::ToEnd } else { QueueOrder::TakeTurns };
        let mut desk = Desk::new(Some(1), order);
        let askers: Vec<_> = (0..6).map(|n| desk.asker(n)).collect();
        let mut waiting = Vec::new();
        let mut running = Vec::new();
        let (mut limit, mut revision) = (1_usize, 1);
        for step in steps {
            let grown = desk.line.running;
            match step {
                Step::Join(n, person) => {
                    let asker = askers[usize::from(n)];
                    let who = if person { PERSON } else { NOBODY };
                    waiting.push((desk.join(asker, who), person.then_some(asker.family)));
                }
                Step::PickUp(n) => {
                    if let Some(asked) = pick(&mut waiting, n) {
                        if desk.starts(asked.0) {
                            running.push(asked.1);
                        } else {
                            waiting.push(asked);
                        }
                    }
                }
                Step::Release(n) => {
                    if let Some(family) = pick(&mut running, n) {
                        desk.line.release(family, desk.now);
                    }
                }
                Step::GiveUp(n) => desk.give_up(askers[usize::from(n)]),
                Step::Withdraw(n) => {
                    if let Some((ticket, _)) = pick(&mut waiting, n) {
                        desk.line.withdraw(ticket, desk.now);
                    }
                }
                Step::Pass(seconds) => {
                    desk.pass(Duration::from_secs(seconds.into()));
                    let now = desk.now;
                    desk.line.settle(now);
                }
                Step::Limit(new) => {
                    limit = usize::from(new);
                    revision += 1;
                    let now = desk.now;
                    desk.line.configure(&server(Some(new.into()), order, revision), now);
                }
            }
            let line = &desk.line;
            prop_assert_eq!(line.running, running.len() + line.granted.len());
            prop_assert!(line.running <= limit.max(grown));
            let kept = line.kept.values().any(|kept| kept.slot_until.is_some());
            prop_assert!(line.waiting.is_empty() || kept || line.running >= limit);
        }
    }
}
