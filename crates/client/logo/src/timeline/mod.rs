//! A compiled sequence: timed frames sampled by elapsed time, ending on a resting frame.
use crate::prelude::*;

use crate::frame::Frame;
use crate::units::Cells;

/// A transform of the whole line while a frame shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    /// Text and background swap.
    Invert,
    /// The sign alone swaps.
    Stamp,
    /// The line leaves upwards.
    SlideOut,
    /// The line arrives from below.
    SlideIn,
    /// A CRT band opens.
    PowerOn,
    /// A CRT band closes to a dot.
    PowerOff,
    /// A decaying sideways wobble.
    Degauss,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Segment {
    start: Duration,
    length: Duration,
    frame: Frame,
    effect: Option<Effect>,
}

/// What to draw at one instant.
#[derive(Clone, Copy, Debug)]
pub struct Sample<'a> {
    /// The frame.
    pub frame: &'a Frame,
    /// The running effect and its progress in `0..=1`.
    pub effect: Option<(Effect, f32)>,
    /// Time until the frame changes; `None` once landed. Effects change every instant.
    pub next: Option<Duration>,
}

/// An immutable sequence. Past its end it shows the landing frame, so skipping is safe.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Timeline {
    segments: Vec<Segment>,
    duration: Duration,
    landing: Frame,
}

impl Timeline {
    /// No motion: just the landing frame.
    pub fn still(landing: Frame) -> Self {
        Self {
            segments: Vec::new(),
            duration: Duration::ZERO,
            landing,
        }
    }

    pub(crate) fn push(&mut self, length: Duration, frame: Frame, effect: Option<Effect>) {
        if length.is_zero() {
            return;
        }
        self.segments.push(Segment {
            start: self.duration,
            length,
            frame,
            effect,
        });
        self.duration = self.duration.saturating_add(length);
    }

    /// Time until the landing frame.
    pub fn duration(&self) -> Duration {
        self.duration
    }

    /// The frame the sequence ends on.
    pub fn landing(&self) -> &Frame {
        &self.landing
    }

    /// Every frame in order with how long it shows, without the landing.
    pub fn frames(&self) -> impl Iterator<Item = (Duration, &Frame, Option<Effect>)> {
        self.segments.iter().map(|s| (s.length, &s.frame, s.effect))
    }

    /// Whether every frame fits `cells`.
    pub fn fits(&self, cells: Cells) -> bool {
        self.segments
            .iter()
            .map(|s| &s.frame)
            .chain([&self.landing])
            .all(|frame| frame.width() <= cells)
    }

    /// What shows `elapsed` after the start.
    pub fn sample(&self, elapsed: Duration) -> Sample<'_> {
        let after = self
            .segments
            .partition_point(|segment| segment.start <= elapsed);
        let current = after
            .checked_sub(1)
            .and_then(|index| self.segments.get(index))
            .filter(|segment| elapsed < segment.start.saturating_add(segment.length));
        match current {
            Some(segment) => {
                let into = elapsed.saturating_sub(segment.start);
                Sample {
                    frame: &segment.frame,
                    effect: segment
                        .effect
                        .map(|effect| (effect, into.as_secs_f32() / segment.length.as_secs_f32())),
                    next: Some(segment.length.saturating_sub(into)),
                }
            }
            None => Sample {
                frame: &self.landing,
                effect: None,
                next: None,
            },
        }
    }
}
