//! Plays one named variant on sample states, for review; nothing is recorded.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::catalog::{Ctx, Family, Variant, VariantId, row};
use crate::compile::compile;
use crate::event::{Answer, Event, Moment};
use crate::line::resting;
use crate::memory::Memory;
use crate::object::Object;
use crate::question::{Action, ApprovalKey, Pending, Phrasing};
use crate::rng::Rng;
use crate::scene::Scene;
use crate::state::{Activity, Failure, Link, Mode, State, Trust};
use crate::text::Reason;
use crate::timeline::Timeline;
use crate::units::{Cells, Day, Motion, Now, Seed};

struct Sample {
    from: State,
    to: State,
    event: Event,
    memory: Memory,
}

fn asking(command: &str) -> State {
    State {
        activity: Activity::Working,
        pending: Some(Pending {
            key: ApprovalKey(1),
            action: Action::Run(Object::program(command)),
        }),
        ..State::default()
    }
}

/// The situations a moment can happen in; a variant takes the first its condition allows.
fn samples(moment: Moment) -> Vec<Sample> {
    let ready = State::default;
    let working = || State {
        activity: Activity::Working,
        ..ready()
    };
    let root = |family| Memory {
        root: Some(family),
        ..Memory::default()
    };
    let one = |from, to, event| {
        vec![Sample {
            from,
            to,
            event,
            memory: Memory::default(),
        }]
    };
    match moment {
        Moment::Launch => {
            let mut samples = one(ready(), ready(), Event::Launched);
            samples.push(Sample {
                from: ready(),
                to: ready(),
                event: Event::Launched,
                memory: Memory {
                    launched: Some(Day::default()),
                    ..Memory::default()
                },
            });
            samples
        }
        Moment::WorkStart => one(ready(), working(), Event::WorkStarted),
        Moment::WorkDone => one(working(), ready(), Event::WorkFinished),
        Moment::Ask => one(working(), asking("cargo"), Event::Asked),
        Moment::AskNext => one(
            asking("cargo"),
            asking("git"),
            Event::AskedNext(Some(Answer::Yes)),
        ),
        Moment::Answer => [Answer::Yes, Answer::No]
            .into_iter()
            .flat_map(|answer| one(asking("cargo"), working(), Event::Answered(answer)))
            .collect(),
        Moment::Fail => {
            let failed = |activity| State {
                failure: Failure::Unseen,
                activity,
                ..ready()
            };
            [Activity::Idle, Activity::Working]
                .into_iter()
                .flat_map(|activity| {
                    one(working(), failed(activity), Event::Failed(Reason::TimedOut))
                })
                .collect()
        }
        Moment::Interrupt => one(working(), ready(), Event::Interrupted),
        Moment::RootIn => {
            let entered = State {
                trust: Trust::Root,
                ..ready()
            };
            [Memory::default(), root(Family::Command)]
                .into_iter()
                .map(|memory| Sample {
                    from: ready(),
                    to: entered.clone(),
                    event: Event::EnteredRoot,
                    memory,
                })
                .collect()
        }
        Moment::RootOut => {
            let entered = State {
                trust: Trust::Root,
                ..ready()
            };
            [Family::Command, Family::Login]
                .into_iter()
                .map(|family| Sample {
                    from: entered.clone(),
                    to: ready(),
                    event: Event::LeftRoot,
                    memory: root(family),
                })
                .collect()
        }
        Moment::ModeChange => {
            let mode = |mode| State { mode, ..ready() };
            [
                (Mode::Agent, Mode::Plan),
                (Mode::Plan, Mode::Agent),
                (Mode::Plan, Mode::ReadOnly),
            ]
            .into_iter()
            .flat_map(|(from, to)| one(mode(from), mode(to), Event::ChangedMode))
            .collect()
        }
        Moment::NewSession => one(ready(), ready(), Event::NewSession),
        Moment::Theme => one(ready(), ready(), Event::ThemeSwitched),
        Moment::Disconnect | Moment::MasterStop => {
            let down = State {
                link: Link::Down,
                ..ready()
            };
            one(ready(), down, Event::MasterStopped)
        }
        Moment::Reconnect => {
            let down = State {
                link: Link::Down,
                ..ready()
            };
            one(down, ready(), Event::Reconnected)
        }
        Moment::Idle => one(ready(), ready(), Event::Idle),
    }
}

fn allowed(variant: &Variant, sample: &Sample, from: &Scene, to: &Scene) -> bool {
    (variant.when)(&Ctx {
        event: sample.event,
        from,
        to,
        state: &sample.to,
        memory: &sample.memory,
        now: Now::default(),
    })
}

/// The sequence of variant `id` as it would play at `cells`.
pub fn rehearse(id: VariantId, cells: Cells, motion: Motion, seed: Seed) -> Option<Timeline> {
    let variant = row(id)?;
    let samples = samples(variant.moment);
    let scenes = |s: &Sample| {
        (
            Scene::new(&s.from, Phrasing::default()),
            Scene::new(&s.to, Phrasing::default()),
        )
    };
    let sample = samples
        .iter()
        .find(|sample| {
            let (from, to) = scenes(sample);
            allowed(variant, sample, &from, &to)
        })
        .or_else(|| samples.first())?;
    let (from, to) = scenes(sample);
    if motion == Motion::Reduced {
        return Some(Timeline::still(resting(&to, cells, motion)));
    }
    let ctx = Ctx {
        event: sample.event,
        from: &from,
        to: &to,
        state: &sample.to,
        memory: &sample.memory,
        now: Now::default(),
    };
    let mut rng = Rng::new(seed.0);
    let steps = variant.script(&ctx, &mut rng);
    Some(compile(&steps, &from, &to, cells, &mut rng))
}
