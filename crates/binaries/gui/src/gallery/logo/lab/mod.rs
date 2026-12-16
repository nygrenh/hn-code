//! The lab's own director and what its buttons do to it.
use crate::prelude::*;

use std::sync::Arc;
use std::time::Instant;

use client_logo::{
    Action, Activity, Answer, ApprovalKey, Cells, Cue, Day, Director, Failure, Link, Memory, Mode,
    Motion, Now, Object, Pending, Reason, Seed, Show, Stage, Stamp, State, Tick, Toggle, Trust,
    VariantId, Viewing, rehearse,
};

/// Something the app could report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Fire {
    Launch,
    Work,
    Done,
    Ask,
    Yes,
    No,
    Fail,
    Interrupt,
    Root,
    Plan,
    ReadOnly,
    NewSession,
    Theme,
    Connection,
    StopMaster,
}

#[derive(Clone, Debug)]
pub(crate) enum LabMsg {
    Fire(Fire),
    Force(VariantId),
    Width(Cells),
    Motion(Motion),
    Wake,
}

/// A director of its own, so reviewing changes nothing the app remembers.
#[derive(Debug)]
pub(crate) struct Lab {
    director: Director,
    pub(super) epoch: Instant,
    pub(super) viewing: Viewing,
    forced: Option<Show>,
    approvals: u128,
}

impl Lab {
    pub(crate) fn new() -> Self {
        let viewing = Viewing::default();
        let memory = Memory {
            seed: crate::logo::seed(),
            ..Memory::default()
        };
        Self {
            director: Director::new(State::default(), memory, viewing, Now::default()),
            epoch: Instant::now(),
            viewing,
            forced: None,
            approvals: 0,
        }
    }

    fn now(&self) -> Now {
        let since = self.epoch.elapsed();
        Now {
            tick: Tick::new(since),
            stamp: Stamp::new(since.as_secs()),
            day: Day::new(0),
        }
    }

    pub(crate) fn update(&mut self, message: LabMsg) {
        let now = self.now();
        match message {
            LabMsg::Fire(fire) => self.fire(fire, now),
            LabMsg::Force(id) => self.force(id, now),
            LabMsg::Width(cells) => self.viewing.cells = cells,
            LabMsg::Motion(motion) => self.viewing.motion = motion,
            LabMsg::Wake => {
                if self.forced.take().is_none() {
                    self.director.wake(now);
                }
            }
        }
        self.director.view(self.viewing, now);
    }

    fn force(&mut self, id: VariantId, now: Now) {
        let seed =
            Seed(self.director.memory().seed.0 ^ u64::from(now.tick.since_epoch().subsec_nanos()));
        self.forced = rehearse(id, self.viewing.cells, self.viewing.motion, seed).map(|timeline| {
            let wake = now.tick.after(timeline.duration());
            Show {
                stage: Stage::Playing {
                    timeline: Arc::new(timeline),
                    started: now.tick,
                },
                wake: Some(wake),
            }
        });
    }

    fn fire(&mut self, fire: Fire, now: Now) {
        self.forced = None;
        let mut state = self.director.state().clone();
        let mut cues = Vec::new();
        let flip = |mode: Mode, to: Mode| if mode == to { Mode::Agent } else { to };
        match fire {
            Fire::Launch => cues.push(Cue::Launched),
            Fire::Work => state.activity = Activity::Working,
            Fire::Done => state.activity = Activity::Idle,
            Fire::Ask => {
                self.approvals += 1;
                state.activity = Activity::Working;
                state.pending = Some(Pending {
                    key: ApprovalKey(self.approvals),
                    action: Action::Run(Object::program("cargo")),
                });
            }
            Fire::Yes | Fire::No => {
                state.pending = None;
                cues.push(Cue::Answered(if fire == Fire::Yes {
                    Answer::Yes
                } else {
                    Answer::No
                }));
            }
            Fire::Fail => {
                state.activity = Activity::Idle;
                state.failure = Failure::Unseen;
                cues.push(Cue::Failed(Reason::TimedOut));
            }
            Fire::Interrupt => {
                state.activity = Activity::Idle;
                cues.push(Cue::Interrupted);
            }
            Fire::Root => {
                state.trust = match state.trust {
                    Trust::Ask => Trust::Root,
                    Trust::Root => Trust::Ask,
                };
                cues.push(Cue::ByUser(Toggle::Trust));
            }
            Fire::Plan => {
                state.mode = flip(state.mode, Mode::Plan);
                cues.push(Cue::ByUser(Toggle::Mode));
            }
            Fire::ReadOnly => {
                state.mode = flip(state.mode, Mode::ReadOnly);
                cues.push(Cue::ByUser(Toggle::Mode));
            }
            Fire::NewSession => {
                state.failure = Failure::Clear;
                cues.push(Cue::NewSession);
            }
            Fire::Theme => cues.push(Cue::ThemeSwitched),
            Fire::Connection => {
                state.link = match state.link {
                    Link::Up => Link::Down,
                    Link::Down => Link::Up,
                };
            }
            Fire::StopMaster => {
                state.link = Link::Down;
                cues.push(Cue::MasterStopped);
            }
        }
        // Repeated clicks on a toggle must not be damped here.
        if matches!(fire, Fire::Root | Fire::Plan | Fire::ReadOnly | Fire::Theme) {
            self.director = Director::new(
                self.director.state().clone(),
                self.director.memory().clone(),
                self.viewing,
                now,
            );
        }
        self.director.observe(state, &cues, now);
    }

    /// What the previews draw.
    pub(super) fn show(&self) -> Show {
        self.forced.clone().unwrap_or_else(|| self.director.show())
    }
}
