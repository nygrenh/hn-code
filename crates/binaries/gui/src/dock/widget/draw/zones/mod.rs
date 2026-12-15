//! Drag feedback: drop zones, dock edges and the snapped result outline.
use crate::prelude::*;

use iced::advanced::Renderer as _;
use iced::{Color, Rectangle, Vector};

use super::super::super::geom::{center_rect, outer_band, translate, visible, zone_strips};
use super::super::super::pane::Pane;
use super::super::super::target::Target;
use super::super::super::tree::Zone;
use super::super::Dock;
use super::super::state::DockState;
use super::{dashed, fill, outline};

/// Width of an outer drop edge.
const EDGE: f32 = 3.0;

impl<M> Dock<'_, M> {
    /// While dragging: the home slot, the zones under the pointer and of the held target, the
    /// dock edges, and an outline of the result once snapped. All on the frozen layout.
    pub(super) fn draw_zones(
        &self,
        st: &DockState,
        renderer: &mut iced::Renderer,
        origin: Vector,
        viewport: &Rectangle,
    ) {
        let (Some(f), Some(at)) = (st.drag.frozen(), st.drag.at()) else {
            return;
        };
        let a = |al: f32| Color {
            a: al,
            ..self.view.accent
        };
        let prm = &self.params;
        let abs = |r: Rectangle| translate(r, origin);
        let pending = st.drag.pending();
        let strong = if st.drag.target().is_some() {
            0.34
        } else {
            0.2
        };
        let hint = 0.07;
        renderer.with_layer(*viewport, |r| {
            // The vacated slot: a clear placeholder rather than an empty hole.
            let home = abs(f.home);
            fill(r, home, a(0.05), 10.0);
            dashed(r, home, a(0.55));

            // Dock edges that can be docked to.
            for z in Zone::EDGES
                .into_iter()
                .filter(|z| f.allowed(Target::Outer(*z)))
            {
                let band = abs(outer_band(f.dock, z, prm));
                let edge = match z {
                    Zone::Left => Rectangle {
                        width: EDGE,
                        ..band
                    },
                    Zone::Right => Rectangle {
                        x: band.x + band.width - EDGE,
                        width: EDGE,
                        ..band
                    },
                    Zone::Top => Rectangle {
                        height: EDGE,
                        ..band
                    },
                    Zone::Bottom | Zone::Center => Rectangle {
                        y: band.y + band.height - EDGE,
                        height: EDGE,
                        ..band
                    },
                };
                fill(r, edge, a(0.35), 0.0);
                if pending == Some(Target::Outer(z)) {
                    fill(r, band, a(strong), 6.0);
                }
            }

            // Zones of the pane under the pointer, and of the held target's pane.
            let under = Pane::ALL
                .into_iter()
                .find(|&k| k != f.src && visible(f.rects[k]) && f.rects[k].contains(at));
            let held = match pending {
                Some(Target::Pane { to, .. }) => Some(to),
                Some(Target::Outer(_) | Target::Tab { .. }) | None => None,
            };
            let mut panes = Vec::new();
            for k in [under, held].into_iter().flatten() {
                if !panes.contains(&k) {
                    panes.push(k);
                }
            }
            for k in panes {
                let pr = f.rects[k];
                let c = abs(center_rect(pr, prm));
                if under == Some(k) {
                    for z in Zone::EDGES {
                        if f.allowed(Target::Pane { to: k, zone: z }) {
                            for s in zone_strips(pr, z, prm, 6.0) {
                                fill(r, abs(s), a(hint), 0.0);
                            }
                        }
                    }
                    if f.allowed(Target::Pane {
                        to: k,
                        zone: Zone::Center,
                    }) {
                        fill(r, c, a(hint + 0.05), 8.0);
                        outline(r, c, a(0.4), 1.5, 8.0);
                    }
                }
                match pending {
                    Some(Target::Pane {
                        to,
                        zone: Zone::Center,
                    }) if to == k => {
                        fill(r, c, a(strong), 8.0);
                        outline(r, c, a(0.9), 2.0, 8.0);
                    }
                    Some(Target::Pane { to, zone }) if to == k => {
                        for s in zone_strips(pr, zone, prm, 3.0) {
                            fill(r, abs(s), a(strong), 0.0);
                        }
                    }
                    Some(Target::Pane { .. } | Target::Outer(_) | Target::Tab { .. }) | None => {}
                }
            }

            for tab in f
                .arrangement
                .tabs()
                .filter(|tab| f.allowed(Target::Tab { to: tab.pane }))
            {
                let target = Target::Tab { to: tab.pane };
                let strength = if pending == Some(target) {
                    strong
                } else {
                    hint
                };
                fill(r, abs(tab.bounds), a(strength), 4.0);
            }

            // Preview the fitted body or tab of every pane in the proposed move.
            if let Some(target) = st.ghost {
                let arrangement = f.preview(target);
                for k in Pane::ALL {
                    let pane = arrangement.panes[k];
                    let local = arrangement
                        .tab(k)
                        .filter(|_| k == f.src)
                        .map_or(pane, |tab| tab.bounds);
                    if !visible(local) {
                        continue;
                    }
                    let b = abs(local);
                    if k == f.src {
                        fill(r, b, a(0.12), 10.0);
                        outline(r, b, a(0.9), 2.0, 10.0);
                    } else {
                        outline(r, b, a(0.3), 1.0, 10.0);
                    }
                }
            }
        });
    }
}
