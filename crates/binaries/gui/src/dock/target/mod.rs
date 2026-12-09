//! Drop targets: what a pointer position means on a frozen layout, and the one way to apply it.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::{Point, Rectangle, Size};

use super::fit::{Arrangement, FitOptions, fit};
use super::geom::{dist_to_pane_zone, dist_to_rect, outer_band, pane_zone, visible};
use super::pane::{Pane, Panes};
use super::params::Params;
use super::tree::{Node, SplitId, Zone};

/// Split id used for previews; real drops take the app's next id.
pub(crate) const PREVIEW_ID: SplitId = SplitId::new(u32::MAX);

/// Where a dragged pane would go.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Target {
    /// Next to (or, for `Center`, swapped with) another pane.
    Pane { to: Pane, zone: Zone },
    /// Swap with a pane represented on a tab strip.
    Tab { to: Pane },
    /// Docked to one side of the whole dock; never `Center`.
    Outer(Zone),
}

impl Target {
    /// Every target that can exist.
    #[cfg(test)]
    pub(crate) fn all() -> Vec<Self> {
        let panes = Pane::ALL
            .into_iter()
            .flat_map(|to| Zone::ALL.map(|zone| Self::Pane { to, zone }));
        panes
            .chain(Zone::EDGES.map(Self::Outer))
            .chain(Pane::ALL.map(|to| Self::Tab { to }))
            .collect()
    }
}

/// One flag per dock edge.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Edges {
    left: bool,
    right: bool,
    top: bool,
    bottom: bool,
}

impl Edges {
    /// The flag of `zone`; `Center` is never set.
    pub(crate) const fn get(self, zone: Zone) -> bool {
        match zone {
            Zone::Left => self.left,
            Zone::Right => self.right,
            Zone::Top => self.top,
            Zone::Bottom => self.bottom,
            Zone::Center => false,
        }
    }

    /// Sets the flag of `zone`; `Center` is ignored.
    pub(crate) fn set(&mut self, zone: Zone, on: bool) {
        match zone {
            Zone::Left => self.left = on,
            Zone::Right => self.right = on,
            Zone::Top => self.top = on,
            Zone::Bottom => self.bottom = on,
            Zone::Center => {}
        }
    }
}

/// What the pointer is over, judged on the frozen layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Hit {
    Target(Target),
    /// A divider, the pane's own slot or a spot with no valid zone: the current target is kept.
    Gap,
    /// Outside the dock.
    Free,
}

/// The layout as it was when the drag began, in dock-local coordinates. Never changes.
#[derive(Clone, Debug)]
pub(crate) struct Frozen {
    pub(crate) src: Pane,
    pub(crate) tree: Node,
    pub(crate) options: FitOptions,
    pub(crate) dock: Rectangle,
    pub(crate) rects: Panes<Rectangle>,
    pub(crate) arrangement: Arrangement,
    pub(crate) home: Rectangle,
    pub(crate) params: Params,
    allowed: Vec<Target>,
}

/// The tree after moving `src` to `target`; the only way a move changes the tree.
pub(crate) fn apply(tree: &Node, src: Pane, target: Target, new_id: SplitId) -> Node {
    match target {
        Target::Pane { to, .. } | Target::Tab { to } if to == src => tree.clone(),
        Target::Pane {
            to,
            zone: Zone::Center,
        }
        | Target::Tab { to } => {
            let mut t = tree.clone();
            t.swap(src, to);
            t
        }
        Target::Pane { to, zone } => match tree.clone().remove(src) {
            Some(rest) => rest.insert(to, src, zone, new_id),
            None => tree.clone(),
        },
        Target::Outer(Zone::Center) => tree.clone(),
        Target::Outer(zone) => match tree.clone().remove(src) {
            Some(rest) => rest.wrap(src, zone, new_id),
            None => tree.clone(),
        },
    }
}

impl Frozen {
    #[cfg(test)]
    pub(crate) fn new(
        tree: &Node,
        shown: Panes<bool>,
        size: Size,
        spacing: f32,
        src: Pane,
        params: &Params,
    ) -> Self {
        Self::at(
            tree,
            size,
            FitOptions::for_dock(shown, spacing, params),
            src,
            None,
            params,
        )
    }

    /// Freezes the same fit used by the displayed dock.
    pub(crate) fn at(
        tree: &Node,
        size: Size,
        options: FitOptions,
        src: Pane,
        press: Option<Point>,
        params: &Params,
    ) -> Self {
        let dock = Rectangle::new(Point::ORIGIN, size);
        let arrangement = fit(tree, dock, &options);
        let rects = arrangement.panes;
        let home = arrangement
            .tab(src)
            .filter(|tab| press.is_none_or(|at| tab.bounds.contains(at)))
            .map_or(rects[src], |tab| tab.bounds);
        let mut f = Self {
            src,
            tree: tree.clone(),
            options,
            dock,
            rects,
            arrangement,
            home,
            params: *params,
            allowed: Vec::new(),
        };
        // Swaps, then edges, then outer sides: a later target that looks the same as an earlier
        // one (or as the current layout) is dropped, so the shown zone is the obvious one.
        let current = tree.canon();
        let mut seen = vec![current.clone()];
        let swaps = Pane::ALL.map(|to| Target::Pane {
            to,
            zone: Zone::Center,
        });
        let edges = Pane::ALL
            .into_iter()
            .flat_map(|to| Zone::EDGES.map(|zone| Target::Pane { to, zone }));
        let outer = Zone::EDGES.map(Target::Outer);
        let tabs: Vec<_> = f
            .arrangement
            .tabs()
            .map(|tab| Target::Tab { to: tab.pane })
            .collect();
        for t in swaps.into_iter().chain(edges).chain(outer).chain(tabs) {
            if !f.compute_allowed(t) {
                continue;
            }
            let canon = apply(&f.tree, src, t, PREVIEW_ID).canon();
            // Outer sides differ in size from pane targets, so only the layout itself rules them out.
            let ok = if matches!(t, Target::Outer(_) | Target::Tab { .. }) {
                canon != current
            } else if seen.contains(&canon) {
                false
            } else {
                seen.push(canon);
                true
            };
            if ok {
                f.allowed.push(t);
            }
        }
        f
    }

    /// Whether dropping on `t` is offered (decided at construction).
    pub(crate) fn allowed(&self, t: Target) -> bool {
        self.allowed.contains(&t)
    }

    /// Whether the live layout still equals the frozen one.
    pub(crate) fn matches(&self, tree: &Node, options: &FitOptions, size: Size) -> bool {
        self.tree == *tree && self.options == *options && self.dock.size() == size
    }

    pub(crate) fn preview(&self, target: Target) -> Arrangement {
        let moved = apply(&self.tree, self.src, target, PREVIEW_ID);
        let mut options = self.options;
        options.preferred = options.preferred.map(|rank| rank.min(u64::MAX - 1));
        options.preferred[self.src] = u64::MAX;
        fit(&moved, self.dock, &options)
    }

    /// The move must keep the number of available regions and offer a real
    /// extraction when dragging a tab to an edge.
    fn compute_allowed(&self, target: Target) -> bool {
        if !self.options.shown[self.src] {
            return false;
        }
        let edge = match target {
            Target::Tab { to } => return to != self.src && self.arrangement.tab(to).is_some(),
            Target::Pane { to, zone } => {
                if to == self.src || !visible(self.rects[to]) {
                    return false;
                }
                zone != Zone::Center
            }
            Target::Outer(Zone::Center) => return false,
            Target::Outer(Zone::Left | Zone::Right | Zone::Top | Zone::Bottom) => true,
        };
        let moved = self.preview(target);
        let regions = |layout: &Arrangement| layout.handles.len() + 1;
        regions(&moved) >= regions(&self.arrangement)
            && (!edge || self.arrangement.tab(self.src).is_none() || moved.pane_is_tiled(self.src))
    }

    /// `zone` of pane `to` if offered, else the nearest offered zone of the same pane.
    fn nearest_allowed(&self, to: Pane, zone: Zone, at: Point) -> Option<Target> {
        let t = Target::Pane { to, zone };
        if self.allowed(t) {
            return Some(t);
        }
        Zone::ALL
            .into_iter()
            .map(|zone| Target::Pane { to, zone })
            .filter(|&t| self.allowed(t))
            .min_by(|a, b| dist(self, *a, at).total_cmp(&dist(self, *b, at)))
    }
}

/// What the pointer would dock to, with the outer bands flagged in `off` switched off.
pub(crate) fn resolve_with(f: &Frozen, at: Point, off: Edges) -> Hit {
    if !f.dock.contains(at) {
        return Hit::Free;
    }
    if let Some(tab) = f
        .arrangement
        .tabs()
        .find(|tab| visible(tab.bounds) && tab.bounds.contains(at))
    {
        let target = Target::Tab { to: tab.pane };
        return if f.allowed(target) {
            Hit::Target(target)
        } else {
            Hit::Gap
        };
    }
    // Outer bands win among pane surfaces; the nearest edge first, so corners pick one side.
    let mut sides: Vec<(Zone, f32)> = Zone::EDGES
        .into_iter()
        .filter(|&z| !off.get(z) && outer_band(f.dock, z, &f.params).contains(at))
        .map(|z| {
            let d = match z {
                Zone::Left => at.x - f.dock.x,
                Zone::Right => f.dock.x + f.dock.width - at.x,
                Zone::Top => at.y - f.dock.y,
                Zone::Bottom | Zone::Center => f.dock.y + f.dock.height - at.y,
            };
            (z, d)
        })
        .collect();
    sides.sort_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((z, _)) = sides
        .into_iter()
        .find(|(z, _)| f.allowed(Target::Outer(*z)))
    {
        return Hit::Target(Target::Outer(z));
    }
    for k in Pane::ALL.into_iter().filter(|&k| k != f.src) {
        let r = f.rects[k];
        if visible(r) && r.contains(at) {
            // A zone that would change nothing stands in for the nearest one that does.
            return f
                .nearest_allowed(k, pane_zone(r, at, &f.params), at)
                .map_or(Hit::Gap, Hit::Target);
        }
    }
    // The pane's own slot, dividers and no-op spots mean nothing: the current target stays.
    Hit::Gap
}

/// Distance from the pointer to the area of a target (0 inside it).
pub(crate) fn dist(f: &Frozen, t: Target, at: Point) -> f32 {
    match t {
        Target::Tab { to } => f
            .arrangement
            .tab(to)
            .map_or(f32::INFINITY, |tab| dist_to_rect(tab.bounds, at)),
        Target::Outer(z) => dist_to_rect(outer_band(f.dock, z, &f.params), at),
        Target::Pane { to, zone } => dist_to_pane_zone(f.rects[to], zone, at, &f.params),
    }
}
