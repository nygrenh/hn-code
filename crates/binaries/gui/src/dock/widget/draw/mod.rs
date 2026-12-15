//! Drawing: panes on their animated rectangles, divider feedback and drag zones.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::{Elevation, Radius};

use iced::advanced::Layout;
use iced::advanced::Renderer as _;
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::Tree as WidgetTree;
use iced::{
    Background, Border, Color, Element, Point, Rectangle, Size, Transformation, Vector, mouse,
};

use super::super::fit::Arrangement;
use super::super::geom::{center_rect, outer_band, translate, visible, zone_strips};
use super::super::pane::{PANE_COUNT, Pane};
use super::super::target::Target;
use super::super::tree::{Axis, Zone};
use super::Dock;
use super::state::DockState;
use super::tabs;
use crate::ui::paint_shadow;

mod zones;

/// `r` shrunk by `sc` about `anchor`.
fn scaled(r: Rectangle, anchor: Point, sc: f32) -> Rectangle {
    Rectangle::new(
        Point::new(
            anchor.x + (r.x - anchor.x) * sc,
            anchor.y + (r.y - anchor.y) * sc,
        ),
        Size::new(r.width * sc, r.height * sc),
    )
}

pub(super) fn fill(renderer: &mut iced::Renderer, bounds: Rectangle, color: Color, radius: f32) {
    let border = Border {
        radius: radius.into(),
        ..Border::default()
    };
    renderer.fill_quad(
        Quad {
            bounds,
            border,
            ..Quad::default()
        },
        Background::Color(color),
    );
}

pub(super) fn outline(
    renderer: &mut iced::Renderer,
    bounds: Rectangle,
    color: Color,
    width: f32,
    radius: f32,
) {
    let border = Border {
        color,
        width,
        radius: radius.into(),
    };
    renderer.fill_quad(
        Quad {
            bounds,
            border,
            ..Quad::default()
        },
        Background::Color(Color::TRANSPARENT),
    );
}

/// A dashed rectangle outline.
pub(super) fn dashed(renderer: &mut iced::Renderer, r: Rectangle, color: Color) {
    const DASH: f32 = 10.0;
    const GAP: f32 = 7.0;
    const W: f32 = 2.0;
    let mut run = |x: f32, y: f32, len: f32, horizontal: bool| {
        let mut o = 0.0;
        while o < len {
            let l = DASH.min(len - o);
            let b = if horizontal {
                Rectangle::new(Point::new(x + o, y), Size::new(l, W))
            } else {
                Rectangle::new(Point::new(x, y + o), Size::new(W, l))
            };
            fill(renderer, b, color, 1.0);
            o += DASH + GAP;
        }
    };
    run(r.x, r.y, r.width, true);
    run(r.x, r.y + r.height - W, r.width, true);
    run(r.x, r.y, r.height, false);
    run(r.x + r.width - W, r.y, r.height, false);
}

/// One pane drawn at its spring rectangle, shrunk by `sc` about `anchor`.
struct PaneDraw<'d, 'a, M> {
    child: &'d Element<'a, M>,
    tree: &'d WidgetTree,
    layout: Layout<'d>,
    rect: Rectangle,
    cursor: mouse::Cursor,
    sc: f32,
    anchor: Point,
}

impl<M> PaneDraw<'_, '_, M> {
    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        viewport: &Rectangle,
    ) {
        let r = self.rect;
        let Some(clip) = visible(r)
            .then_some(scaled(r, self.anchor, self.sc))
            .and_then(|s| s.intersection(viewport))
        else {
            return;
        };
        // Align the content to the animated rectangle, whatever position it was laid out at.
        let node = self.layout.bounds();
        let shift = Vector::new(r.x - node.x, r.y - node.y);
        // The child sees the visible region in its own coordinates, so it only draws what shows.
        let seen = if self.sc < 1.0 {
            Rectangle::new(node.position(), r.size())
        } else {
            Rectangle {
                x: clip.x - shift.x,
                y: clip.y - shift.y,
                ..clip
            }
        };
        let (a, sc) = (self.anchor, self.sc);
        let shrink = Transformation::translate(a.x, a.y)
            * Transformation::scale(sc)
            * Transformation::translate(-a.x, -a.y);
        renderer.with_layer(clip, |ren| {
            ren.with_transformation(shrink, |ren| {
                ren.with_translation(shift, |ren| {
                    self.child.as_widget().draw(
                        self.tree,
                        ren,
                        theme,
                        style,
                        self.layout,
                        self.cursor,
                        &seen,
                    );
                });
            });
        });
    }
}

impl<M> Dock<'_, M> {
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the iced Widget::draw signature"
    )]
    pub(super) fn draw_all(
        &self,
        tree: &WidgetTree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let st = tree.state.downcast_ref::<DockState>();
        let bounds = layout.bounds();
        let origin = Vector::new(bounds.x, bounds.y);
        let geo = &st.arrangement;
        let dragged = st.drag.frozen().map(|f| f.src);
        let lifted_tab = st
            .drag
            .frozen()
            .and_then(|f| f.arrangement.tab(f.src).filter(|tab| tab.bounds == f.home));
        let mut lifted = None;
        for (((pane, label), state), label_layout) in Pane::ALL
            .into_iter()
            .zip(self.children.iter().skip(PANE_COUNT))
            .zip(tree.children.iter().skip(PANE_COUNT))
            .zip(layout.children().skip(PANE_COUNT))
        {
            let Some(group) = geo
                .groups
                .iter()
                .find(|group| group.tabs.iter().any(|tab| tab.pane == pane))
            else {
                continue;
            };
            let area = label_layout.bounds();
            if visible(area)
                && let Some(clip) = area.intersection(viewport)
            {
                renderer.with_layer(clip, |r| {
                    tabs::paint_skin(
                        r,
                        area,
                        self.view.accent,
                        group.selected == pane,
                        st.tab_focus[pane].0,
                    );
                    label
                        .as_widget()
                        .draw(state, r, theme, style, label_layout, cursor, &clip);
                });
            }
        }
        for (((k, child), state), child_layout) in Pane::ALL
            .into_iter()
            .zip(&self.children)
            .zip(&tree.children)
            .zip(layout.children())
        {
            let tethered = Some(k) == dragged && lifted_tab.is_none();
            let area = translate(geo.panes[k], origin);
            let rect = if tethered || lifted_tab.is_none_or(|tab| tab.pane != k) {
                translate(st.springs.cur[k], origin)
            } else {
                area
            };
            let pane = PaneDraw {
                child,
                tree: state,
                layout: child_layout,
                rect,
                cursor: if dragged.is_none() && cursor.is_over(rect) {
                    cursor
                } else {
                    mouse::Cursor::Unavailable
                },
                sc: 1.0,
                anchor: Point::ORIGIN,
            };
            if tethered {
                lifted = Some(pane);
            } else if let Some(clip) = area.intersection(viewport) {
                pane.draw(renderer, theme, style, &clip);
            }
        }
        self.draw_handles(st, geo, renderer, origin);
        if let Some(tab) = lifted_tab {
            let at = translate(st.springs.cur[tab.pane], origin);
            if let Some(clip) = at.intersection(viewport) {
                renderer.with_layer(clip, |r| {
                    tabs::paint_skin(r, at, self.view.accent, true, false);
                    tabs::paint_label(r, at, tab.pane, style.text_color, self.label_size);
                });
            }
            self.draw_zones(st, renderer, origin, viewport);
        }

        // The dragged pane goes on top, shrunk about the grab point, with a shadow while lifted.
        let Some(mut pane) = lifted else { return };
        let cur = pane.rect;
        pane.sc = 1.0 - (1.0 - st.lift_scale) * st.lift_shown;
        pane.anchor = Point::new(
            cur.x + st.grab.x.min(cur.width),
            cur.y + st.grab.y.min(cur.height),
        );
        if st.lift > 0.01 {
            let mut shadow = Elevation::Lifted.shadow(true);
            shadow.color.a *= st.lift;
            shadow.offset.y *= st.lift;
            shadow.blur_radius *= st.lift;
            let bounds = scaled(cur, pane.anchor, pane.sc);
            renderer.with_layer(*viewport, |r| {
                paint_shadow(r, bounds, Radius::Lg.base(), shadow)
            });
        }
        pane.cursor = mouse::Cursor::Unavailable;
        pane.draw(renderer, theme, style, viewport);
        self.draw_zones(st, renderer, origin, viewport);
    }

    /// Divider feedback.
    fn draw_handles(
        &self,
        st: &DockState,
        geo: &Arrangement,
        renderer: &mut iced::Renderer,
        origin: Vector,
    ) {
        let lit = |id| st.hovered == Some(id) || st.resizing == Some(id);
        for h in geo.handles.iter().filter(|h| lit(h.id)) {
            let hit = translate(h.hit, origin);
            let line = match h.axis {
                Axis::Row => Rectangle::new(
                    Point::new(hit.center_x() - 1.0, hit.y + 8.0),
                    Size::new(2.0, hit.height - 16.0),
                ),
                Axis::Col => Rectangle::new(
                    Point::new(hit.x + 8.0, hit.center_y() - 1.0),
                    Size::new(hit.width - 16.0, 2.0),
                ),
            };
            let a = if st.resizing == Some(h.id) { 0.9 } else { 0.5 };
            fill(
                renderer,
                line,
                Color {
                    a,
                    ..self.view.accent
                },
                1.0,
            );
        }
    }
}
