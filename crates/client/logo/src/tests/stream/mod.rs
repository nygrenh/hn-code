//! Invariants over long seeded streams of everything that can happen.
use crate::prelude::*;

use crate::catalog::Family;
use crate::director::Viewing;
use crate::rng::Rng;
use crate::{
    Action, Activity, Answer, Cells, Cue, Director, Failure, Link, Memory, Mode, Moment, Motion,
    Now, Object, Reason, Stage, State, Tier, Toggle, Tone, Trust, VariantId, Visibility, frame,
    resting, variants,
};

use super::support::{at, memory, pending, story};

fn pick<T: Copy>(rng: &mut Rng, items: &[T]) -> T {
    let index = usize::try_from(rng.below(items.len() as u64)).unwrap();
    items.iter().copied().nth(index).unwrap()
}

/// Any width the sidebar can have.
fn width(rng: &mut Rng) -> Cells {
    Cells::new(3 + u16::try_from(rng.below(20)).unwrap())
}

/// Changes one thing about the world.
fn step(rng: &mut Rng, state: &mut State, key: &mut u128) -> Vec<Cue> {
    match rng.below(12) {
        0 => state.activity = pick(rng, &[Activity::Idle, Activity::Working]),
        1 => {
            *key += 1;
            state.pending = Some(pending(*key, Action::Run(Object::program("cargo"))));
        }
        2 if state.pending.is_some() => {
            state.pending = None;
            return vec![Cue::Answered(pick(rng, &[Answer::Yes, Answer::No]))];
        }
        3 => {
            state.failure = Failure::Unseen;
            return vec![Cue::Failed(pick(rng, &[Reason::Unknown, Reason::TimedOut]))];
        }
        4 => state.failure = Failure::Clear,
        5 => {
            state.trust = match state.trust {
                Trust::Ask => Trust::Root,
                Trust::Root => Trust::Ask,
            };
            if rng.below(4) != 0 {
                return vec![Cue::ByUser(Toggle::Trust)];
            }
        }
        6 => {
            state.mode = pick(rng, &[Mode::Agent, Mode::Plan, Mode::ReadOnly]);
            return vec![Cue::ByUser(Toggle::Mode)];
        }
        7 => state.link = pick(rng, &[Link::Up, Link::Up, Link::Down]),
        8 => return vec![Cue::ThemeSwitched],
        9 => return vec![Cue::Interrupted],
        10 => return vec![Cue::NewSession],
        _ => return vec![Cue::Launched],
    }
    Vec::new()
}

/// The variant that was recorded since `before`, with its moment.
fn played(director: &Director, before: &Memory) -> Option<(Moment, VariantId)> {
    let id = director
        .memory()
        .seen
        .iter()
        .find(|(id, seen)| before.seen.get(id).is_none_or(|old| old.count < seen.count))
        .map(|(id, _)| *id)?;
    let info = variants().find(|info| info.id == id)?;
    Some((info.moment, id))
}

fn check_stage(director: &Director) {
    let cells = director.viewing().cells;
    let state = director.state();
    let Stage::Playing { timeline, .. } = director.show().stage else {
        return;
    };
    assert_eq!(director.viewing().motion, Motion::Full);
    assert_eq!(director.viewing().visibility, Visibility::Seen);
    assert!(timeline.fits(cells), "{:?}", story(&timeline));
    // Never lands on a frame the state has left behind.
    assert_eq!(timeline.landing(), &frame(&director.scene(), cells));
    let printed = timeline
        .frames()
        .any(|(_, f, _)| f.spans.iter().any(|s| s.tone == Tone::Dim));
    let failing = director
        .memory()
        .recent
        .get(&Moment::Fail)
        .is_some_and(|ids| ids.last().is_some_and(|id| id.name() == "X-fail"));
    if printed && !failing {
        assert_eq!(state.failure, Failure::Clear, "{:?}", story(&timeline));
    }
}

#[test]
fn streams_keep_the_invariants() {
    for seed in 0..40 {
        let mut rng = Rng::new(seed);
        let mut cells = width(&mut rng);
        let viewing = Viewing {
            cells,
            ..Viewing::default()
        };
        let mut director = Director::new(State::default(), memory(seed), viewing, at(0));
        let (mut state, mut key, mut secs) = (State::default(), 0, 0);
        let mut denied: Option<u64> = None;
        for _ in 0..600 {
            secs += pick(&mut rng, &[0, 1, 2, 20, 700, 90_000]);
            if rng.below(20) == 0 {
                cells = width(&mut rng);
                director.view(Viewing { cells, ..viewing }, at(secs));
            }
            let cues = step(&mut rng, &mut state, &mut key);
            if cues.contains(&Cue::Answered(Answer::No)) {
                denied = Some(secs);
            }
            let (before, rooted) = (director.memory().clone(), director.memory().rooted);
            let login = director.entered() == Family::Login;
            let busy = state.activity == Activity::Working || state.pending.is_some();
            let now: Now = at(secs);
            director.observe(state.clone(), &cues, now);
            check_stage(&director);
            match played(&director, &before) {
                Some((Moment::RootIn, id)) if id.name() == "R-incident" => {
                    assert!(rooted, "refused the first root");
                    assert!(denied.is_none_or(|at| secs - at > 600));
                    assert!(!busy);
                }
                Some((Moment::RootOut, id)) => {
                    assert_eq!(id.name() == "Q-logout", login);
                }
                Some(_) | None => {}
            }
            if let Some(wake) = director.show().wake
                && rng.below(3) == 0
            {
                let mut later = at(secs);
                later.tick = wake.max(later.tick);
                director.wake(later);
                check_stage(&director);
            }
        }
        // However it got here, the rest frame is the state's.
        let mut end = at(secs + 100_000);
        end.stamp = at(secs).stamp;
        director.wake(end);
        if let Stage::Resting { scene, motion, .. } = director.show().stage {
            let drawn = resting(&scene, cells, motion);
            assert_eq!(drawn, resting(&director.scene(), cells, motion));
        }
    }
}

#[test]
fn a_simulated_year_holds_the_gaps() {
    let tiers: Vec<_> = variants().collect();
    let tier_of = |id| tiers.iter().find(|v| v.id == id).unwrap().tier;
    let mut director = Director::new(State::default(), memory(5), Viewing::default(), at(0));
    let mut rng = Rng::new(11);
    let (mut state, mut key) = (State::default(), 0);
    let mut last_of_tier = std::collections::BTreeMap::<Tier, u64>::new();
    let mut incidents = Vec::new();
    let mut lectures = 0;
    let mut distinct = std::collections::BTreeSet::new();
    let mut secs = 0;
    while secs < 365 * 86_400 {
        secs += 30 + rng.below(3 * 3600);
        // Every other turn the user flips root from a quiet prompt.
        let cues = if rng.below(2) == 0 {
            step(&mut rng, &mut state, &mut key)
        } else {
            state = State {
                trust: state.trust,
                ..State::default()
            };
            director.observe(state.clone(), &[], at(secs - 1));
            state.trust = match state.trust {
                Trust::Ask => Trust::Root,
                Trust::Root => Trust::Ask,
            };
            vec![Cue::ByUser(Toggle::Trust)]
        };
        let before = director.memory().clone();
        director.observe(state.clone(), &cues, at(secs));
        let Some((_, id)) = played(&director, &before) else {
            continue;
        };
        distinct.insert(id);
        let tier = tier_of(id);
        let gap = match tier {
            Tier::Uncommon => 600,
            Tier::Rare => 86_400,
            Tier::Epic => 7 * 86_400,
            Tier::Base | Tier::Common => 0,
        };
        if let Some(last) = last_of_tier.insert(tier, secs) {
            assert!(secs - last >= gap, "{tier:?} after {}s", secs - last);
        }
        match id.name() {
            "R-incident" => incidents.push(secs),
            "R-lecture" => lectures += 1,
            _ => {}
        }
    }
    assert_eq!(lectures, 1);
    assert!(!incidents.is_empty());
    for pair in incidents.windows(2) {
        let [first, second] = pair else { continue };
        assert!(second - first >= 7 * 86_400);
    }
    assert!(distinct.len() > 20, "{distinct:?}");
}
