//! Fits the shown leaves into the dock without changing the saved split tree.
use crate::prelude::*;

use iced::{Point, Rectangle, Size};

use super::pane::{Pane, Panes};
use super::tree::{Axis, Node, SplitId};

use plan::{Plan, candidates, place_tabs};

mod plan;

const HANDLE_SLOP: f32 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FitOptions {
    pub(crate) shown: Panes<bool>,
    pub(crate) mins: Panes<Size>,
    pub(crate) spacing: f32,
    pub(crate) tab_height: f32,
    pub(crate) preferred: Panes<u64>,
}

impl FitOptions {
    /// Theme metrics for one view. The enclosing widget already removes outer padding.
    pub(crate) fn for_dock(
        shown: Panes<bool>,
        spacing: f32,
        params: &super::params::Params,
    ) -> Self {
        Self {
            shown,
            mins: Panes::from_fn(|_| Size::new(params.min_w, params.min_h)),
            spacing,
            tab_height: 32.0,
            preferred: Panes::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FitHandle {
    pub(crate) id: SplitId,
    pub(crate) axis: Axis,
    pub(crate) hit: Rectangle,
    pub(crate) container: Rectangle,
    pub(crate) first_min: f32,
    pub(crate) second_min: f32,
}

impl FitHandle {
    /// Converts the pointer's position into a ratio over the gap-free split.
    pub(crate) fn ratio_at(self, at: Point, spacing: f32) -> Option<f32> {
        let start = match self.axis {
            Axis::Row => self.container.x,
            Axis::Col => self.container.y,
        };
        let position = match self.axis {
            Axis::Row => at.x,
            Axis::Col => at.y,
        };
        let available = (axis_length(self.axis, self.container.size()) - spacing).max(0.0);
        if available <= 0.0 || !position.is_finite() {
            return None;
        }
        let first = fitted_length(
            position - start - spacing / 2.0,
            available,
            self.first_min,
            self.second_min,
        );
        Some(first / available)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tab {
    pub(crate) pane: Pane,
    pub(crate) bounds: Rectangle,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TabGroup {
    pub(crate) strip: Rectangle,
    pub(crate) body: Rectangle,
    pub(crate) tabs: Vec<Tab>,
    pub(crate) selected: Pane,
    /// The available space cannot satisfy even the root group's minima.
    pub(crate) constrained: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Arrangement {
    pub(crate) panes: Panes<Rectangle>,
    pub(crate) handles: Vec<FitHandle>,
    pub(crate) groups: Vec<TabGroup>,
}

impl Arrangement {
    pub(crate) fn tabs(&self) -> impl Iterator<Item = &Tab> {
        self.groups.iter().flat_map(|group| &group.tabs)
    }

    pub(crate) fn tab(&self, pane: Pane) -> Option<&Tab> {
        self.tabs().find(|tab| tab.pane == pane)
    }

    pub(crate) fn pane_is_tiled(&self, pane: Pane) -> bool {
        self.tab(pane).is_none() && super::geom::visible(self.panes[pane])
    }
}

/// Each candidate is a pruning of the visible tree. The six-pane bound keeps
/// enumeration small and lets it maximize the number of simultaneous bodies.
pub(crate) fn fit(tree: &Node, area: Rectangle, options: &FitOptions) -> Arrangement {
    let area = Rectangle::new(
        area.position(),
        Size::new(nonnegative(area.width), nonnegative(area.height)),
    );
    let options = FitOptions {
        mins: options
            .mins
            .map(|size| Size::new(nonnegative(size.width), nonnegative(size.height))),
        spacing: nonnegative(options.spacing),
        tab_height: nonnegative(options.tab_height),
        ..*options
    };
    let mut members = Vec::new();
    tree.collect(&mut members);
    members.retain(|pane| options.shown[*pane]);
    let mut arrangement = Arrangement::default();
    let mut best: Option<Plan> = None;
    for plan in candidates(tree, &options) {
        if plan.min.width <= area.width
            && plan.min.height <= area.height
            && best.as_ref().is_none_or(|best| plan.regions > best.regions)
        {
            best = Some(plan);
        }
    }
    if let Some(plan) = best {
        plan.place(area, &options, &mut arrangement);
    } else if !members.is_empty() {
        place_tabs(members, area, &options, true, &mut arrangement);
    }
    arrangement
}

fn slot(axis: Axis, area: Rectangle, offset: f32, length: f32) -> Rectangle {
    match axis {
        Axis::Row => Rectangle::new(
            Point::new(area.x + offset, area.y),
            Size::new(length, area.height),
        ),
        Axis::Col => Rectangle::new(
            Point::new(area.x, area.y + offset),
            Size::new(area.width, length),
        ),
    }
}

fn axis_length(axis: Axis, size: Size) -> f32 {
    match axis {
        Axis::Row => size.width,
        Axis::Col => size.height,
    }
}

fn fitted_length(length: f32, available: f32, first_min: f32, second_min: f32) -> f32 {
    let low = first_min.min(available);
    let high = (available - second_min).max(low);
    length.clamp(low, high)
}

fn nonnegative(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}
