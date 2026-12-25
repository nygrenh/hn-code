//! Random steps in random order: nothing is lost, given twice or taken away.
use crate::prelude::*;

use proptest::prelude::*;

use super::*;

#[derive(Clone, Copy, Debug)]
enum Step {
    Join(u8),
    PickUp(u8),
    Release(u8),
    GiveUp(u8),
    Withdraw(u8),
    Pass(u8),
    Limit(u8),
    Order(bool),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => any::<u8>().prop_map(Step::Join),
        4 => any::<u8>().prop_map(Step::PickUp),
        3 => any::<u8>().prop_map(Step::Release),
        1 => any::<u8>().prop_map(Step::GiveUp),
        1 => any::<u8>().prop_map(Step::Withdraw),
        1 => any::<u8>().prop_map(Step::Pass),
        1 => (1..5_u8).prop_map(Step::Limit),
        1 => any::<bool>().prop_map(Step::Order),
    ]
}

fn pick<T>(items: &mut Vec<T>, n: u8) -> Option<T> {
    let at = usize::from(n).checked_rem(items.len())?;
    Some(items.remove(at))
}

struct Case {
    desk: Desk,
    /// Two agents of each of four groups, three times: for a person, an agent and nobody.
    turns: Vec<(Turn, WorkOrigin)>,
    waiting: Vec<(usize, Ticket)>,
    running: Vec<usize>,
    /// Turns that just released their slot and must find it again.
    keeps: Vec<(usize, Instant)>,
    limit: u8,
    order: QueueOrder,
    revision: i64,
    joined: usize,
    ended: usize,
}

impl Case {
    fn new() -> Self {
        let order = QueueOrder::ToEnd;
        let mut desk = Desk::new(Some(1), order);
        let mut turns = Vec::new();
        for origin in [PERSON, AGENT, NOBODY] {
            for agent in 0..8 {
                turns.push((desk.turn(agent / 2, agent), origin));
            }
        }
        Self {
            desk,
            turns,
            waiting: Vec::new(),
            running: Vec::new(),
            keeps: Vec::new(),
            limit: 1,
            order,
            revision: 1,
            joined: 0,
            ended: 0,
        }
    }

    fn configure(&mut self) {
        self.revision += 1;
        let server = server(Some(self.limit.into()), self.order, self.revision);
        self.desk.line.configure(&server, self.desk.now);
        self.keeps.clear();
    }

    fn pick_up(&mut self, n: u8) {
        if let Some((at, ticket)) = pick(&mut self.waiting, n) {
            if self.desk.starts(ticket) {
                self.running.push(at);
            } else {
                self.waiting.push((at, ticket));
            }
        }
    }

    fn release(&mut self, n: u8) {
        let Some(at) = pick(&mut self.running, n) else {
            return;
        };
        let place = self.turns[at].0.place;
        let line = &self.desk.line;
        // With a lowered limit the slot itself is gone.
        let room = line.taken() <= usize::from(self.limit);
        let keeps = self.order == QueueOrder::ToEnd && self.turns[at].1 != NOBODY;
        let goes_on = line.turns.get(&place).is_some_and(|turn| turn.running == 1);
        let asks = self.waiting.iter().any(|(other, _)| *other == at);
        if room && keeps && goes_on && !asks {
            self.keeps.push((at, self.desk.now + KEEP));
        }
        self.desk.release(self.turns[at].0);
        self.ended += 1;
    }

    fn step(&mut self, step: Step) -> Result<(), TestCaseError> {
        match step {
            Step::Join(n) => {
                let at = usize::from(n) % self.turns.len();
                let (turn, origin) = self.turns[at];
                let ticket = self.desk.join(turn, origin);
                self.joined += 1;
                if let Some(kept) = self.keeps.iter().position(|(kept, _)| *kept == at) {
                    let (_, until) = self.keeps.remove(kept);
                    if self.desk.now < until {
                        prop_assert!(
                            self.desk.line.granted.contains(&ticket),
                            "a change inside a turn"
                        );
                    }
                }
                self.waiting.push((at, ticket));
            }
            Step::PickUp(n) => self.pick_up(n),
            Step::Release(n) => self.release(n),
            Step::GiveUp(n) => {
                let at = usize::from(n) % self.turns.len();
                self.desk.give_up(self.turns[at].0);
                self.keeps.retain(|(kept, _)| *kept != at);
            }
            Step::Withdraw(n) => {
                if let Some((_, ticket)) = pick(&mut self.waiting, n) {
                    self.desk.line.withdraw(ticket, self.desk.now);
                    self.ended += 1;
                }
            }
            Step::Pass(seconds) => self.desk.pass(Duration::from_secs(seconds.into())),
            Step::Limit(limit) => {
                self.limit = limit;
                self.configure();
            }
            Step::Order(to_end) => {
                self.order = match to_end {
                    true => QueueOrder::ToEnd,
                    false => QueueOrder::TakeTurns,
                };
                self.configure();
            }
        }
        self.desk.settle();
        Ok(())
    }

    fn check(&self, running_before: usize) -> Result<(), TestCaseError> {
        let line = &self.desk.line;
        let limit = usize::from(self.limit);
        prop_assert_eq!(line.running, self.running.len() + line.granted.len());
        prop_assert_eq!(self.waiting.len(), line.waiting.len() + line.granted.len());
        prop_assert!(line.running <= limit.max(running_before));
        prop_assert!(line.taken() <= limit.max(line.running));
        prop_assert!(
            line.waiting.is_empty() || line.taken() >= limit,
            "a free slot"
        );
        Ok(())
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1_000))]

    #[test]
    fn every_request_starts_leaves_or_is_refused(
        steps in proptest::collection::vec(step(), 1..200),
        closes in any::<bool>(),
    ) {
        let mut case = Case::new();
        for step in steps {
            let before = case.desk.line.running;
            case.step(step)?;
            case.check(before)?;
        }
        if closes {
            case.desk.line.close();
        }
        // Everything that runs ends; whoever waits then gets a slot, or hears of the close.
        let most = case.waiting.len() + case.running.len() + 1;
        let mut rounds = 0;
        while !case.waiting.is_empty() || !case.running.is_empty() {
            rounds += 1;
            prop_assert!(rounds <= most, "somebody waits for ever");
            // Each goes to the end of the list when it does not start.
            for _waiter in 0..case.waiting.len() {
                case.pick_up(0);
            }
            while !case.running.is_empty() {
                let turn = case.turns[case.running[0]].0;
                case.release(0);
                case.desk.give_up(turn);
            }
            // A turn whose place is kept has ended by now, or its time has.
            case.desk.pass(KEEP);
            case.desk.settle();
            let (desk, ended) = (&mut case.desk, &mut case.ended);
            case.waiting.retain(|(_, ticket)| {
                let granted = desk.line.granted.contains(ticket);
                let refused = !granted && desk.line.standing(*ticket, desk.now) == Standing::Closed;
                *ended += usize::from(refused);
                !refused
            });
        }
        prop_assert_eq!(case.joined, case.ended);
        prop_assert_eq!(case.desk.line.running, 0);
    }
}
