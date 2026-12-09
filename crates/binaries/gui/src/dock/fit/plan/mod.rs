//! Candidate pruning and placement for one fitted dock.
use crate::prelude::*;

use iced::{Rectangle, Size};

use super::super::pane::Pane;
use super::super::tree::{Axis, Node, SplitId};
use super::{
    Arrangement, FitHandle, FitOptions, HANDLE_SLOP, Tab, TabGroup, axis_length, fitted_length,
    slot,
};

#[derive(Clone)]
pub(super) struct Plan {
    pub(super) min: Size,
    pub(super) regions: usize,
    node: Layout,
}

#[derive(Clone)]
enum Layout {
    Pane(Pane),
    Tabs(Vec<Pane>),
    Split {
        id: SplitId,
        axis: Axis,
        ratio: f32,
        first: Box<Plan>,
        second: Box<Plan>,
    },
}

pub(super) fn candidates(node: &Node, options: &FitOptions) -> Vec<Plan> {
    match node {
        Node::Leaf(pane) => options.shown[*pane]
            .then(|| Plan {
                min: options.mins[*pane],
                regions: 1,
                node: Layout::Pane(*pane),
            })
            .into_iter()
            .collect(),
        Node::Split {
            id,
            axis,
            ratio,
            a,
            b,
        } => {
            let first = candidates(a, options);
            let second = candidates(b, options);
            if first.is_empty() {
                return second;
            }
            if second.is_empty() {
                return first;
            }
            let mut plans = Vec::new();
            for a in &first {
                for b in &second {
                    let min = match axis {
                        Axis::Row => Size::new(
                            a.min.width + options.spacing + b.min.width,
                            a.min.height.max(b.min.height),
                        ),
                        Axis::Col => Size::new(
                            a.min.width.max(b.min.width),
                            a.min.height + options.spacing + b.min.height,
                        ),
                    };
                    plans.push(Plan {
                        min,
                        regions: a.regions + b.regions,
                        node: Layout::Split {
                            id: *id,
                            axis: *axis,
                            ratio: *ratio,
                            first: Box::new(a.clone()),
                            second: Box::new(b.clone()),
                        },
                    });
                }
            }
            let mut panes = Vec::new();
            node.collect(&mut panes);
            panes.retain(|pane| options.shown[*pane]);
            let min = panes.iter().fold(Size::ZERO, |min, pane| {
                Size::new(
                    min.width.max(options.mins[*pane].width),
                    min.height.max(options.mins[*pane].height),
                )
            });
            plans.push(Plan {
                min: Size::new(min.width, min.height + options.tab_height),
                regions: 1,
                node: Layout::Tabs(panes),
            });
            plans
        }
    }
}

impl Plan {
    pub(super) fn place(self, area: Rectangle, options: &FitOptions, out: &mut Arrangement) {
        match self.node {
            Layout::Pane(pane) => out.panes[pane] = area,
            Layout::Tabs(members) => place_tabs(members, area, options, false, out),
            Layout::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => {
                let total = axis_length(axis, area.size());
                let gap = options.spacing.min(total);
                let available = total - gap;
                let first_min = axis_length(axis, first.min);
                let second_min = axis_length(axis, second.min);
                let ratio = if ratio.is_finite() { ratio } else { 0.5 };
                let length = fitted_length(available * ratio, available, first_min, second_min);
                let second_at = (length + gap).min(total);
                let hit_start = (length - HANDLE_SLOP).max(0.0);
                let hit_end = (second_at + HANDLE_SLOP).min(total);
                out.handles.push(FitHandle {
                    id,
                    axis,
                    hit: slot(axis, area, hit_start, hit_end - hit_start),
                    container: area,
                    first_min,
                    second_min,
                });
                first.place(slot(axis, area, 0.0, length), options, out);
                second.place(slot(axis, area, second_at, total - second_at), options, out);
            }
        }
    }
}

pub(super) fn place_tabs(
    members: Vec<Pane>,
    area: Rectangle,
    options: &FitOptions,
    constrained: bool,
    out: &mut Arrangement,
) {
    let Some(selected) = members
        .iter()
        .copied()
        .rev()
        .max_by_key(|pane| options.preferred[*pane])
    else {
        return;
    };
    let height = area.height.min(options.tab_height);
    let strip = slot(Axis::Col, area, 0.0, height);
    let body = slot(Axis::Col, area, height, area.height - height);
    let width = strip.width / members.len() as f32;
    let tabs = members
        .into_iter()
        .enumerate()
        .map(|(index, pane)| {
            let left = width * index as f32;
            let right = (width * (index + 1) as f32).min(strip.width);
            Tab {
                pane,
                bounds: slot(Axis::Row, strip, left, (right - left).max(0.0)),
            }
        })
        .collect();
    out.panes[selected] = body;
    out.groups.push(TabGroup {
        strip,
        body,
        tabs,
        selected,
        constrained,
    });
}
