//! Owns the state, the memory, the current play and a one-slot queue.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::BTreeMap;
use std::mem::{Discriminant, discriminant};
use std::sync::Arc;

use crate::catalog::Family;
use crate::event::{Cue, Event, Moment, derive};
use crate::memory::Memory;
use crate::question::{Action, ApprovalKey, Phrasing};
use crate::rng::Rng;
use crate::scene::Scene;
use crate::state::{Activity, SessionKey, State};
use crate::timeline::Timeline;
use crate::units::{Cells, Motion, Now, Tick};

mod schedule;

/// Whether anyone can see the logo.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Visibility {
    /// In a visible, focused window.
    #[default]
    Seen,
    /// Hidden or unfocused: nothing plays and nothing is recorded.
    Unseen,
}

/// How the host shows the logo.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Viewing {
    /// Width available.
    pub cells: Cells,
    /// Motion preference.
    pub motion: Motion,
    /// Whether it is seen.
    pub visibility: Visibility,
}

impl Default for Viewing {
    fn default() -> Self {
        Self {
            cells: Cells::SIDEBAR,
            motion: Motion::Full,
            visibility: Visibility::Seen,
        }
    }
}

/// What to draw.
#[derive(Clone, Debug)]
pub enum Stage {
    /// The resting frame of a scene.
    Resting {
        /// The scene; draw it with [`crate::resting`] at the measured width.
        scene: Scene,
        /// Motion preference.
        motion: Motion,
        /// When it settled; the blink starts from here.
        since: Tick,
    },
    /// A sequence, sampled by the time since `started`.
    Playing {
        /// The sequence.
        timeline: Arc<Timeline>,
        /// Its start.
        started: Tick,
    },
}

/// What to draw and when to call [`Director::wake`] next.
#[derive(Clone, Debug)]
pub struct Show {
    /// What to draw.
    pub stage: Stage,
    /// The next time something is due.
    pub wake: Option<Tick>,
}

#[derive(Debug)]
struct Playing {
    moment: Moment,
    timeline: Arc<Timeline>,
    started: Tick,
    /// The scene it lands on; once that changes, it is stale.
    target: Scene,
}

impl Playing {
    fn end(&self) -> Tick {
        self.started.after(self.timeline.duration())
    }
}

#[derive(Debug)]
struct Queued {
    event: Event,
    at: Tick,
}

/// Turns observed states into what the logo shows. Never reads a clock or randomness.
#[derive(Debug)]
pub struct Director {
    state: State,
    viewing: Viewing,
    memory: Memory,
    /// Sessions whose root entry was acted out, for the matching exit.
    entered: BTreeMap<SessionKey, Family>,
    phrasing: Phrasing,
    /// The last question's kind, so its wording is not repeated.
    asked: Option<(Discriminant<Action>, Phrasing)>,
    playing: Option<Playing>,
    queued: Option<Queued>,
    /// Recent user toggles, for damping.
    toggles: Vec<Tick>,
    damped_until: Tick,
    born: Tick,
    settled: Tick,
    quiet_since: Tick,
}

impl Director {
    /// A director showing `state` at rest.
    pub fn new(state: State, memory: Memory, viewing: Viewing, now: Now) -> Self {
        Self {
            state,
            viewing,
            memory,
            entered: BTreeMap::new(),
            phrasing: Phrasing::default(),
            asked: None,
            playing: None,
            queued: None,
            toggles: Vec::new(),
            damped_until: Tick::default(),
            born: now.tick,
            settled: now.tick,
            quiet_since: now.tick,
        }
    }

    /// The observed state.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// What it remembers; store it when it changes.
    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    /// How it is shown.
    pub fn viewing(&self) -> Viewing {
        self.viewing
    }

    /// The scene at rest.
    pub fn scene(&self) -> Scene {
        Scene::new(&self.state, self.phrasing)
    }

    /// Takes the latest state and what it cannot say by itself.
    pub fn observe(&mut self, next: State, cues: &[Cue], now: Now) {
        self.settle(now);
        if cues.contains(&Cue::Answered(crate::event::Answer::No)) {
            self.memory.denied = Some(now.stamp);
        }
        let event = derive(&self.state, &next, cues);
        let from = self.scene();
        self.word(&next);
        let changed = self.state != next;
        self.state = next;
        // A sequence landing on anything else would show what is no longer so.
        let scene = self.scene();
        if self.playing.as_ref().is_some_and(|p| p.target != scene) {
            self.playing = None;
        }
        if changed {
            self.settled = now.tick;
        }
        if let Some(event) = event {
            self.quiet_since = now.tick;
            self.schedule(event, &from, now);
        }
    }

    /// Changes how it is shown. Hiding or stilling it drops what plays.
    pub fn view(&mut self, viewing: Viewing, now: Now) {
        if viewing == self.viewing {
            return;
        }
        if viewing.visibility == Visibility::Seen && self.viewing.visibility == Visibility::Unseen {
            self.quiet_since = now.tick;
        }
        self.viewing = viewing;
        self.playing = None;
        self.queued = None;
        self.settled = now.tick;
    }

    /// Notes input, which postpones random effects.
    pub fn touch(&mut self, now: Now) {
        self.quiet_since = now.tick;
    }

    /// Does what is due at `now`.
    pub fn wake(&mut self, now: Now) {
        self.settle(now);
        if self.ambient_due().is_some_and(|due| due <= now.tick) {
            self.quiet_since = now.tick;
            self.ambient(now);
        }
    }

    /// What to draw now, and when to wake.
    pub fn show(&self) -> Show {
        match &self.playing {
            Some(playing) => Show {
                stage: Stage::Playing {
                    timeline: Arc::clone(&playing.timeline),
                    started: playing.started,
                },
                wake: Some(playing.end()),
            },
            None => Show {
                stage: Stage::Resting {
                    scene: self.scene(),
                    motion: self.viewing.motion,
                    since: self.settled,
                },
                wake: self.ambient_due(),
            },
        }
    }

    /// Picks the wording of a newly arrived question.
    fn word(&mut self, next: &State) {
        let Some(pending) = &next.pending else {
            return;
        };
        if self
            .state
            .pending
            .as_ref()
            .is_some_and(|old| old.key == pending.key)
        {
            return;
        }
        let kind = discriminant(&pending.action);
        let mut rng = Rng::new(self.memory.seed.0 ^ u64::from_le_bytes(low(pending.key)));
        let mut phrasing = Phrasing(u8::try_from(rng.below(3)).unwrap_or(0));
        if self.asked == Some((kind, phrasing)) {
            phrasing = Phrasing((phrasing.0 + 1) % 3);
        }
        self.asked = Some((kind, phrasing));
        self.phrasing = phrasing;
    }

    /// How root mode was entered in the shown session.
    pub(crate) fn entered(&self) -> Family {
        self.entered
            .get(&self.state.session)
            .copied()
            .unwrap_or_default()
    }

    fn activity_is_idle(&self) -> bool {
        self.state.activity == Activity::Idle
    }
}

/// The low half of an approval key.
fn low(key: ApprovalKey) -> [u8; 8] {
    let bytes = key.0.to_le_bytes();
    let mut low = [0; 8];
    for (to, from) in low.iter_mut().zip(bytes) {
        *to = from;
    }
    low
}
