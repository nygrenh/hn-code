//! Scheduling: priority, preemption, damping, sight and the queue.
use crate::prelude::*;

use crate::catalog::Family;
use crate::director::Viewing;
use crate::{
    Action, Activity, Cue, Director, Link, Memory, Moment, Motion, Object, SessionKey, Stage,
    State, Toggle, Trust, Visibility,
};

use super::support::{FULL, at, memory, pending, show};

fn director(viewing: Viewing) -> Director {
    Director::new(State::default(), memory(1), viewing, at(0))
}

fn playing(director: &Director) -> bool {
    matches!(director.show().stage, Stage::Playing { .. })
}

fn landing(director: &Director) -> String {
    match director.show().stage {
        Stage::Playing { timeline, .. } => show(timeline.landing()),
        Stage::Resting { scene, motion, .. } => {
            show(&crate::resting(&scene, director.viewing().cells, motion))
        }
    }
}

fn working() -> State {
    State {
        activity: Activity::Working,
        ..State::default()
    }
}

fn asking() -> State {
    State {
        pending: Some(pending(9, Action::Run(Object::program("cargo")))),
        ..working()
    }
}

#[test]
fn unseen_and_reduced_swap_without_recording() {
    let hidden = Viewing {
        visibility: Visibility::Unseen,
        ..Viewing::default()
    };
    let reduced = Viewing {
        motion: Motion::Reduced,
        ..Viewing::default()
    };
    for viewing in [hidden, reduced] {
        let mut director = director(viewing);
        director.observe(asking(), &[], at(1));
        assert!(!playing(&director));
        assert_eq!(director.memory().plays, 0);
        assert!(landing(&director).starts_with("run "));
    }
}

#[test]
fn an_answer_replaces_the_question_it_answers() {
    let mut director = director(Viewing::default());
    director.observe(asking(), &[], at(1));
    assert!(playing(&director));
    director.observe(working(), &[Cue::Answered(crate::Answer::Yes)], at(2));
    let plays = &director.memory().recent;
    assert!(plays.contains_key(&Moment::Answer));
    assert_eq!(landing(&director), "› hn-code▒");
}

#[test]
fn a_question_that_leaves_unanswered_takes_its_sequence_with_it() {
    let mut director = director(Viewing::default());
    director.observe(asking(), &[], at(1));
    director.observe(working(), &[], at(2));
    assert!(!playing(&director));
}

#[test]
fn a_dropped_connection_cuts_to_the_frame() {
    let mut director = director(Viewing::default());
    director.observe(asking(), &[], at(1));
    let down = State {
        link: Link::Down,
        ..asking()
    };
    director.observe(down, &[], at(2));
    assert!(!playing(&director));
    assert_eq!(landing(&director), "› hn-code▯");
}

#[test]
fn root_is_acted_out_only_for_the_users_own_toggle() {
    let root = State {
        trust: Trust::Root,
        ..State::default()
    };
    let mut quiet = director(Viewing::default());
    quiet.observe(root.clone(), &[], at(1));
    assert!(!playing(&quiet));
    let mut acted = director(Viewing::default());
    acted.observe(root, &[Cue::ByUser(Toggle::Trust)], at(1));
    assert!(playing(&acted));
    assert_eq!(landing(&acted), "# hn-code█");
}

#[test]
fn flipping_fast_goes_quiet() {
    let mut director = director(Viewing::default());
    let mut last = false;
    for flip in 0..4 {
        let trust = if flip % 2 == 0 {
            Trust::Root
        } else {
            Trust::Ask
        };
        let state = State {
            trust,
            ..State::default()
        };
        director.observe(state, &[Cue::ByUser(Toggle::Trust)], at(flip + 1));
        last = playing(&director);
    }
    assert!(!last);
}

#[test]
fn lifecycle_waits_behind_attention_briefly() {
    let mut director = director(Viewing::default());
    director.observe(asking(), &[], at(1));
    let done = State {
        activity: Activity::Idle,
        ..asking()
    };
    director.observe(done, &[], at(2));
    let Some(end) = director.show().wake else {
        panic!("the question is playing");
    };
    let mut now = at(3);
    now.tick = end;
    director.wake(now);
    // The question ran for seconds, so the waiting finish expired.
    assert!(!director.memory().recent.contains_key(&Moment::WorkDone));
}

#[test]
fn a_changed_state_cuts_a_stale_sequence() {
    let mut director = director(Viewing::default());
    director.observe(State::default(), &[Cue::Launched], at(1));
    director.observe(
        State {
            session: SessionKey(2),
            link: Link::Down,
            ..State::default()
        },
        &[],
        at(1),
    );
    assert!(!playing(&director));
    assert_eq!(landing(&director), "› hn-code▯");
}

#[test]
fn each_session_is_left_the_way_it_was_entered() {
    let root = |session| State {
        session: SessionKey(session),
        trust: Trust::Root,
        ..State::default()
    };
    let logged_in = (0..200).find_map(|seed| {
        let rooted = Memory {
            rooted: true,
            ..memory(seed)
        };
        let mut director = Director::new(root(1), rooted, Viewing::default(), at(0));
        director.observe(
            State {
                trust: Trust::Ask,
                ..root(1)
            },
            &[],
            at(1),
        );
        director.observe(root(1), &[Cue::ByUser(Toggle::Trust)], at(2));
        (director.entered() == Family::Login).then_some(director)
    });
    let mut director = logged_in.expect("some seed logs in");
    director.observe(root(2), &[], at(3));
    assert_eq!(director.entered(), Family::Command);
    director.observe(root(1), &[], at(4));
    assert_eq!(director.entered(), Family::Login);
}

#[test]
fn a_random_effect_waits_for_a_long_quiet() {
    let mut director = director(Viewing {
        motion: FULL,
        ..Viewing::default()
    });
    let due = director.show().wake.unwrap();
    assert_eq!(due.since_epoch(), Duration::from_secs(30 * 60));
    director.wake(at(60));
    assert_eq!(director.memory().plays, 0);
    director.wake(at(30 * 60));
    assert_eq!(director.memory().ambient.count, 1);
    assert!(director.memory().recent.contains_key(&Moment::Idle));
}
