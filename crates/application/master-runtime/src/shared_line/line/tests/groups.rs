//! Groups of agents share the slot in stretches, and persons go first.
use crate::prelude::*;

use super::*;

const STRETCH: Duration = Duration::from_secs(5 * 60);

/// A group whose agents always have a next turn, as many as are named.
struct Busy {
    group: u8,
    waiting: Vec<(Turn, Ticket)>,
}

impl Busy {
    fn join(desk: &mut Desk, group: u8, agents: &[u8]) -> Self {
        let mut busy = Self {
            group,
            waiting: Vec::new(),
        };
        for agent in agents {
            busy.add(desk, *agent);
        }
        busy
    }

    fn add(&mut self, desk: &mut Desk, agent: u8) {
        let turn = desk.turn(self.group, agent);
        let ticket = desk.join(turn, AGENT);
        self.waiting.push((turn, ticket));
    }

    /// The turn that may run now, if one may.
    fn started(&mut self, desk: &mut Desk) -> Option<Turn> {
        let at = self.waiting.iter().position(|(_, t)| desk.starts(*t))?;
        Some(self.waiting.remove(at).0)
    }
}

/// Runs one turn of whoever may, for `time`; its agent has the next one ready.
fn run(desk: &mut Desk, groups: &mut [Busy], time: Duration) -> (u8, u8) {
    for busy in groups {
        if let Some(turn) = busy.started(desk) {
            desk.pass(time);
            // The next turn asks before the last one ends.
            busy.add(desk, turn.agent);
            desk.end(turn);
            return (turn.group, turn.agent);
        }
    }
    panic!("nobody may run");
}

fn runs(desk: &mut Desk, groups: &mut [Busy], turns: usize, time: Duration) -> Vec<(u8, u8)> {
    (0..turns).map(|_| run(desk, groups, time)).collect()
}

fn groups_of(ran: &[(u8, u8)]) -> Vec<u8> {
    ran.iter().map(|(group, _)| *group).collect()
}

#[test]
fn a_group_has_the_slot_for_a_stretch_and_then_the_next_in_line() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let mut groups = [1, 2, 3].map(|group| Busy::join(&mut desk, group, &[group]));
    let ran = runs(&mut desk, &mut groups, 10, 2 * MINUTE);
    // Three turns of two minutes fill five.
    assert_eq!(groups_of(&ran), [1, 1, 1, 2, 2, 2, 3, 3, 3, 1]);
}

#[test]
fn a_large_group_gets_no_more_than_a_small_one() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let mut groups = [
        Busy::join(&mut desk, 1, &(10..60).collect::<Vec<_>>()),
        Busy::join(&mut desk, 2, &[2]),
    ];
    let ran = groups_of(&runs(&mut desk, &mut groups, 100, MINUTE));
    assert_eq!(ran.iter().filter(|group| **group == 2).count(), 50);
}

#[test]
fn agents_of_a_group_share_by_the_same_stretch() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let mut groups = [Busy::join(&mut desk, 1, &[11, 12])];
    let ran = runs(&mut desk, &mut groups, 7, 2 * MINUTE);
    let agents: Vec<_> = ran.iter().map(|(_, agent)| *agent).collect();
    assert_eq!(agents, [11, 11, 11, 12, 12, 12, 11]);
}

#[test]
fn an_agent_that_waits_for_a_reply_passes_the_slot_on_inside_its_group() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let mut group = Busy::join(&mut desk, 1, &[11, 12]);
    let mut other = Busy::join(&mut desk, 2, &[2]);
    let first = group.started(&mut desk).expect("first in line");
    desk.pass(MINUTE);
    desk.end(first);
    let next = group.started(&mut desk).expect("the group goes on");
    assert_eq!(next.agent, 12);
    // Now nothing of the group is due, so the next group has it at once.
    desk.end(next);
    assert!(other.started(&mut desk).is_some());
}

#[test]
fn nothing_changes_hands_while_nobody_else_waits() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let mut groups = [Busy::join(&mut desk, 1, &[1])];
    let ran = runs(&mut desk, &mut groups, 60, MINUTE);
    assert_eq!(groups_of(&ran), [1; 60]);
}

#[test]
fn a_person_goes_first_at_the_end_of_a_turn_and_the_stretch_goes_on() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let mut groups = [1, 2].map(|group| Busy::join(&mut desk, group, &[group]));
    assert_eq!(run(&mut desk, &mut groups, 2 * MINUTE), (1, 1));
    let runs_now = groups[0].started(&mut desk).expect("its stretch goes on");
    let person = desk.alone(9);
    let asks = desk.join(person, PERSON);
    desk.release(runs_now);
    assert_eq!(desk.ahead(asks), 1, "never in the middle of a turn");
    let step = desk.join(runs_now, AGENT);
    assert!(desk.starts(step));
    groups[0].add(&mut desk, 1);
    desk.pass(MINUTE);
    desk.end(runs_now);
    assert!(desk.starts(asks));
    desk.pass(10 * MINUTE);
    desk.end(person);
    // Three of five minutes were used before; the person's time does not count.
    let ran = runs(&mut desk, &mut groups, 3, MINUTE);
    assert_eq!(groups_of(&ran), [1, 1, 2]);
}

#[test]
fn work_for_an_agent_waits_in_line_also_in_the_group_of_a_person() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let mut groups = [1, 2].map(|group| Busy::join(&mut desk, group, &[group]));
    let main = desk.turn(2, 20);
    let asks = desk.join(main, PERSON);
    let runs_now = groups[0].started(&mut desk).expect("first");
    groups[0].add(&mut desk, 1);
    desk.pass(MINUTE);
    desk.end(runs_now);
    assert!(desk.starts(asks));
    // It starts work for another agent, which does not go first.
    groups[1].add(&mut desk, 21);
    desk.end(main);
    assert_eq!(run(&mut desk, &mut groups, MINUTE), (1, 1));
}

#[test]
fn a_long_tool_ends_a_stretch_that_is_used_up() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let mut groups = [1, 2].map(|group| Busy::join(&mut desk, group, &[group]));
    let turn = groups[0].started(&mut desk).expect("first");
    desk.pass(STRETCH);
    desk.release(turn);
    desk.pass(KEEP);
    let back = desk.join(turn, AGENT);
    let ran = runs(&mut desk, &mut groups[1..], 5, MINUTE);
    assert_eq!(groups_of(&ran), [2; 5]);
    assert!(desk.starts(back));
}

#[test]
fn a_flood_of_messages_leaves_the_agents_a_share() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let mut agents = Busy::join(&mut desk, 1, &[1]);
    let person = desk.alone(100);
    let mut ticket = (person, desk.join(person, PERSON));
    let (mut persons, mut last) = (Duration::ZERO, desk.now);
    let mut longest = Duration::ZERO;
    for n in 0..200_u8 {
        if let Some(turn) = agents.started(&mut desk) {
            longest = longest.max(desk.now - last);
            desk.pass(MINUTE);
            last = desk.now;
            agents.add(&mut desk, 1);
            desk.end(turn);
        } else {
            assert!(desk.starts(ticket.1));
            desk.pass(MINUTE);
            persons += MINUTE;
            // The next message is always there already.
            let next = desk.alone(101_u8.wrapping_add(n));
            let waits = desk.join(next, PERSON);
            desk.end(ticket.0);
            ticket = (next, waits);
        }
    }
    assert_eq!(longest, STRETCH, "before the first one, then in turns");
    assert!(
        persons > 100 * MINUTE,
        "persons still have the larger share"
    );
}

#[test]
fn two_slots_serve_two_groups_and_neither_waits_for_ever() {
    let mut desk = Desk::new(Some(2), QueueOrder::ToEnd);
    let mut groups = [1, 2, 3].map(|group| Busy::join(&mut desk, group, &[group]));
    let mut ran = Vec::new();
    for _round in 0..6 {
        let running: Vec<_> = groups
            .iter_mut()
            .enumerate()
            .filter_map(|(at, busy)| Some((at, busy.started(&mut desk)?)))
            .collect();
        assert_eq!(running.len(), 2);
        desk.pass(STRETCH);
        for (at, turn) in &running {
            groups[*at].add(&mut desk, turn.agent);
        }
        for (_, turn) in &running {
            desk.end(*turn);
            ran.push(turn.group);
        }
    }
    for group in 1..=3 {
        assert_eq!(ran.iter().filter(|ran| **ran == group).count(), 4);
    }
}
