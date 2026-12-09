//! The drag state machine. Pure: `step` maps (state, input) to (state, effects).
//! Coordinates are dock-local; time is the duration since the widget's epoch.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

use iced::{Point, Size, Vector};

use super::fit::FitOptions;
use super::geom::outer_band;
use super::pane::Pane;
use super::params::Params;
use super::target::{Edges, Frozen, Target};
use super::tree::{Node, Zone};

pub(crate) use live::{Decision, Motion, decide};

use live::{Candidate, Live};

mod live;

/// Time since the drag clock's epoch.
pub(crate) type Time = Duration;

/// Where a drag is.
#[derive(Clone, Debug, Default)]
pub(crate) enum Drag {
    #[default]
    Idle,
    /// Title bar pressed, not yet moved far enough.
    Pressed { pane: Pane, at: Point },
    /// Lifted and following the pointer.
    Floating {
        f: Box<Frozen>,
        grab: Vector,
        at: Point,
        off: Edges,
        cand: Candidate,
        mo: Motion,
    },
    /// Docked into a target (its result is previewed).
    Snapped {
        f: Box<Frozen>,
        grab: Vector,
        at: Point,
        off: Edges,
        target: Target,
        cand: Candidate,
        mo: Motion,
    },
    /// Released; the pane springs into its slot.
    Settling { pane: Pane, dropped: bool },
}

/// What happened.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Input {
    Press(Pane, Point),
    Move(Point, Time),
    Tick(Time),
    Release,
    Cancel,
    /// The tree, the shown panes or the size changed under the drag.
    LayoutChanged,
}

/// What the widget must do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Effect {
    /// Show the layout with the pane at this target, or the original (`None`).
    Preview(Option<Target>),
    Drop {
        src: Pane,
        target: Target,
    },
    /// Springs should head for the (possibly changed) targets, keeping pointer momentum.
    Retarget,
    Redraw,
    Capture,
}

/// The live layout a drag starts from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ctx<'a> {
    pub(crate) tree: &'a Node,
    pub(crate) options: FitOptions,
    pub(crate) size: Size,
    pub(crate) params: &'a Params,
}

impl Drag {
    fn live(self) -> Result<Live, Self> {
        match self {
            Self::Floating {
                f,
                grab,
                at,
                off,
                cand,
                mo,
            } => Ok(Live {
                f,
                grab,
                at,
                off,
                cand,
                mo,
                target: None,
            }),
            Self::Snapped {
                f,
                grab,
                at,
                off,
                target,
                cand,
                mo,
            } => Ok(Live {
                f,
                grab,
                at,
                off,
                cand,
                mo,
                target: Some(target),
            }),
            other @ (Self::Idle | Self::Pressed { .. } | Self::Settling { .. }) => Err(other),
        }
    }

    /// Advances the machine by one input.
    pub(crate) fn step(self, input: Input, cx: &Ctx<'_>) -> (Self, Vec<Effect>) {
        match (self.live(), input) {
            (Err(Self::Idle), Input::Press(pane, at)) => (Self::Pressed { pane, at }, vec![]),
            (Err(Self::Pressed { pane, at }), Input::Move(p, t)) => {
                let crowded = cx.options.shown.count() > 1;
                if p.distance(at) <= cx.params.drag_threshold || !crowded {
                    return (Self::Pressed { pane, at }, vec![]);
                }
                let f = Box::new(Frozen::at(
                    cx.tree,
                    cx.size,
                    cx.options,
                    pane,
                    Some(at),
                    cx.params,
                ));
                let grab = Vector::new(at.x - f.home.x, at.y - f.home.y);
                // A grab inside an outer band must not dock to it until the pointer left it once.
                let mut off = Edges::default();
                for z in Zone::EDGES {
                    off.set(z, outer_band(f.dock, z, &f.params).contains(at));
                }
                let mo = Motion::new(at, t);
                Live {
                    f,
                    grab,
                    at,
                    off,
                    cand: None,
                    mo,
                    target: None,
                }
                .track(p, t)
            }
            (Err(Self::Pressed { .. }), Input::Release | Input::Cancel | Input::LayoutChanged) => {
                (Self::Idle, vec![])
            }
            (Ok(l), Input::Move(p, t)) => l.track(p, t),
            (Ok(l), Input::Tick(t)) => {
                let at = l.at;
                l.track(at, t)
            }
            (Ok(l), Input::Release) => l.release(),
            (Ok(l), Input::Cancel | Input::LayoutChanged) => l.cancel(),
            (Ok(l), Input::Press(..)) => (l.into_drag(), vec![]),
            (Err(other), _) => (other, vec![]),
        }
    }

    /// The pane being dragged or settling.
    pub(crate) fn pane(&self) -> Option<Pane> {
        match self {
            Self::Floating { f, .. } | Self::Snapped { f, .. } => Some(f.src),
            Self::Settling { pane, .. } => Some(*pane),
            Self::Idle | Self::Pressed { .. } => None,
        }
    }

    /// Lifted, snapped or settling: the pane is out of normal flow.
    pub(crate) fn is_active(&self) -> bool {
        self.pane().is_some()
    }

    /// Following the pointer, snapped or not.
    pub(crate) const fn is_lifted(&self) -> bool {
        matches!(self, Self::Floating { .. } | Self::Snapped { .. })
    }

    /// The frozen layout of a lifted drag.
    pub(crate) fn frozen(&self) -> Option<&Frozen> {
        match self {
            Self::Floating { f, .. } | Self::Snapped { f, .. } => Some(f),
            Self::Idle | Self::Pressed { .. } | Self::Settling { .. } => None,
        }
    }

    /// The pointer of a lifted drag.
    pub(crate) const fn at(&self) -> Option<Point> {
        match self {
            Self::Floating { at, .. } | Self::Snapped { at, .. } => Some(*at),
            Self::Idle | Self::Pressed { .. } | Self::Settling { .. } => None,
        }
    }

    /// The snapped target.
    pub(crate) const fn target(&self) -> Option<Target> {
        match self {
            Self::Snapped { target, .. } => Some(*target),
            Self::Idle | Self::Pressed { .. } | Self::Floating { .. } | Self::Settling { .. } => {
                None
            }
        }
    }

    /// Offset of the grab point from the dragged pane's top-left corner.
    pub(crate) const fn grab(&self) -> Option<Vector> {
        match self {
            Self::Floating { grab, .. } | Self::Snapped { grab, .. } => Some(*grab),
            Self::Idle | Self::Pressed { .. } | Self::Settling { .. } => None,
        }
    }

    /// The snapped target, else the one still waiting out its delay.
    pub(crate) fn pending(&self) -> Option<Target> {
        match self {
            Self::Snapped { target, .. } => Some(*target),
            Self::Floating { cand, .. } => cand.map(|(t, _)| t),
            Self::Idle | Self::Pressed { .. } | Self::Settling { .. } => None,
        }
    }
}
