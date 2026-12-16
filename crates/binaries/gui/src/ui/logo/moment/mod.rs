//! What the logo looks like at one instant, and when that changes.
use crate::prelude::*;

use std::borrow::Cow;
use std::time::Duration;

use client_logo::{Cells, CursorShape, Effect, Frame, Show, Stage, Tick};

/// Half of one working blink.
const BLINK: Duration = Duration::from_millis(530);
/// The first "off" comes early, so a start of work reads at once.
const BLINK_LEAD: Duration = Duration::from_millis(265);
/// What one instant shows.
pub(super) struct Moment<'a> {
    pub(super) frame: Cow<'a, Frame>,
    pub(super) effect: Option<(Effect, f32)>,
    pub(super) cursor_shown: bool,
    /// Until this changes; `None` while it stays.
    pub(super) next: Option<Duration>,
}

impl<'a> Moment<'a> {
    /// What `show` looks like at `now`, `cells` wide.
    pub(super) fn at(show: &'a Show, cells: Cells, now: Tick) -> Self {
        let (frame, effect, next, since) = match &show.stage {
            Stage::Resting {
                scene,
                motion,
                since,
            } => {
                let frame = client_logo::resting(scene, cells, *motion);
                (Cow::Owned(frame), None, None, *since)
            }
            Stage::Playing { timeline, started } => {
                let sample = timeline.sample(now.since(*started));
                let landed = started.after(timeline.duration());
                (
                    Cow::Borrowed(sample.frame),
                    sample.effect,
                    sample.next,
                    landed,
                )
            }
        };
        let blinking = frame
            .cursor
            .is_some_and(|c| c.shape == CursorShape::Blinking);
        let (cursor_shown, blink) = if blinking {
            let into = now.since(since).saturating_add(BLINK_LEAD);
            let halves = into.as_millis() / BLINK.as_millis();
            let left = into.as_millis() % BLINK.as_millis();
            let left = BLINK.saturating_sub(Duration::from_millis(
                u64::try_from(left).unwrap_or_default(),
            ));
            (halves.is_multiple_of(2), Some(left))
        } else {
            (true, None)
        };
        Self {
            frame,
            effect,
            cursor_shown,
            next: [next, blink].into_iter().flatten().min(),
        }
    }
}
