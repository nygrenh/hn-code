//! Priority, preemption, coalescing and damping; playback starts and ends here.
use crate::prelude::*;

use std::sync::Arc;

use crate::catalog::{Ctx, Family};
use crate::event::{Event, Moment, Priority};
use crate::rng::Rng;
use crate::scene::Scene;
use crate::select::choose;
use crate::units::{Motion, Now, Tick};

use super::{Director, Playing, Queued, Visibility};

/// How long a waiting lifecycle moment stays worth playing.
const PATIENCE: Duration = ms(1500);
/// This many toggles within the window quieten the logo for a while.
const TOGGLES: usize = 3;
const TOGGLE_WINDOW: Duration = Duration::from_secs(10);
const DAMPING: Duration = Duration::from_secs(30);
/// Random effects: how long it must be quiet, how soon after start, how many a day.
const AMBIENT_QUIET: Duration = Duration::from_secs(30 * 60);
const AMBIENT_AFTER_LAUNCH: Duration = Duration::from_secs(2 * 60);
const AMBIENT_PER_DAY: u8 = 3;

/// What becomes of a moment that arrives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Verdict {
    Play,
    Queue,
    Drop,
}

/// `playing` against `incoming`: higher or equal preempts, lifecycle waits, the rest is lost.
pub(crate) fn verdict(playing: Option<Moment>, incoming: Moment) -> Verdict {
    let Some(current) = playing else {
        return Verdict::Play;
    };
    let answers = matches!(current, Moment::Ask | Moment::AskNext)
        && matches!(incoming, Moment::Answer | Moment::Interrupt);
    if answers || incoming.priority() >= current.priority() {
        Verdict::Play
    } else if incoming.priority() >= Priority::Lifecycle {
        Verdict::Queue
    } else {
        Verdict::Drop
    }
}

/// Whether the event would act on the prompt, which a question hides.
const fn needs_prompt(event: Event) -> bool {
    matches!(
        event,
        Event::EnteredRoot
            | Event::LeftRoot
            | Event::ChangedMode
            | Event::NewSession
            | Event::ThemeSwitched
    )
}

const fn is_toggle(event: Event) -> bool {
    matches!(
        event,
        Event::EnteredRoot | Event::LeftRoot | Event::ChangedMode | Event::ThemeSwitched
    )
}

impl Director {
    pub(super) fn schedule(&mut self, event: Event, from: &Scene, now: Now) {
        if is_toggle(event) {
            self.count_toggle(now.tick);
        }
        match verdict(self.playing.as_ref().map(|p| p.moment), event.moment()) {
            Verdict::Play => self.perform(event, from, now),
            Verdict::Queue => {
                self.queued = Some(Queued {
                    event,
                    at: now.tick,
                });
            }
            Verdict::Drop => {}
        }
    }

    fn count_toggle(&mut self, at: Tick) {
        self.toggles.retain(|t| at.since(*t) < TOGGLE_WINDOW);
        self.toggles.push(at);
        if self.toggles.len() >= TOGGLES {
            self.damped_until = at.after(DAMPING);
        }
    }

    /// Replaces what plays with `event`'s sequence, or with a plain swap.
    fn perform(&mut self, event: Event, from: &Scene, now: Now) {
        let moment = event.moment();
        if needs_prompt(event) && self.state.pending.is_some() {
            return;
        }
        self.playing = None;
        self.settled = now.tick;
        if moment.priority() == Priority::Connection {
            self.queued = None;
        }
        if !self.start(event, from, now)
            && event == Event::EnteredRoot
            && self.memory.root.is_some()
        {
            // A quiet entry is left with `exit`.
            self.memory.root = Some(Family::Command);
        }
    }

    /// Whether a variant was chosen; it is recorded only then.
    fn start(&mut self, event: Event, from: &Scene, now: Now) -> bool {
        let moment = event.moment();
        let viewing = self.viewing;
        let damped = moment.priority() == Priority::Echo && now.tick < self.damped_until;
        if viewing.visibility == Visibility::Unseen
            || viewing.motion == Motion::Reduced
            || viewing.cells.is_collapsed()
            || damped
        {
            return false;
        }
        let to = self.scene();
        let ctx = Ctx {
            event,
            from,
            to: &to,
            state: &self.state,
            memory: &self.memory,
            now,
        };
        let salt = self.memory.plays.wrapping_mul(0x2545_f491_4f6c_dd1d);
        let mut rng = Rng::new(self.memory.seed.0 ^ salt ^ now.stamp.secs());
        let Some((variant, timeline)) = choose(&ctx, viewing.cells, &mut rng) else {
            return false;
        };
        self.memory
            .record(variant.id, moment, variant.tier, now.stamp);
        if let Some(family) = variant.family() {
            self.memory.root = Some(family);
        }
        if moment == Moment::Launch {
            self.memory.launched = Some(now.day);
        }
        if !timeline.duration().is_zero() {
            let asks = matches!(to, Scene::Asking(_));
            self.playing = Some(Playing {
                moment,
                timeline: Arc::new(timeline),
                started: now.tick,
                question: self.state.pending.as_ref().map(|p| p.key).filter(|_| asks),
            });
        }
        true
    }

    /// Ends a finished play and lets a waiting moment follow.
    pub(super) fn settle(&mut self, now: Now) {
        let Some(end) = self.playing.as_ref().map(Playing::end) else {
            return;
        };
        if now.tick < end {
            return;
        }
        self.playing = None;
        self.settled = end;
        if let Some(queued) = self.queued.take()
            && now.tick.since(queued.at) <= PATIENCE
        {
            let from = self.scene();
            self.perform(queued.event, &from, now);
        }
    }

    /// When the next random effect may play: only on a fully quiet, ready prompt.
    pub(super) fn ambient_due(&self) -> Option<Tick> {
        let ready = self.playing.is_none()
            && self.viewing.visibility == Visibility::Seen
            && self.viewing.motion == Motion::Full
            && !self.viewing.cells.is_collapsed()
            && self.activity_is_idle()
            && matches!(self.scene(), Scene::Ready(_));
        ready.then(|| {
            self.quiet_since
                .after(AMBIENT_QUIET)
                .max(self.born.after(AMBIENT_AFTER_LAUNCH))
        })
    }

    pub(super) fn ambient(&mut self, now: Now) {
        if self.memory.ambient_on(now.day) >= AMBIENT_PER_DAY {
            return;
        }
        let from = self.scene();
        if self.start(Event::Idle, &from, now) {
            self.memory.count_ambient(now.day);
        }
    }
}
