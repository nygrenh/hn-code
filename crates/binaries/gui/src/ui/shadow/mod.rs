//! Soft drop shadows from stacked translucent quads, replacing `iced::Shadow`,
//! which tiny-skia redraws unclipped on every partial redraw until it turns black.
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{self, Tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::{Border, Color, Element, Event, Length, Rectangle, Shadow, Size, Vector, mouse};

/// Pixels of blur each ring covers.
const RING_STEP: f32 = 4.0;
/// Upper bound on rings, so a wide blur stays cheap.
const MAX_RINGS: u16 = 12;

/// Corner radius of modal panels.
pub(crate) const PANEL_RADIUS: f32 = 14.0;

/// The shadow under a modal panel, scaled by its fade `t`.
pub(crate) fn modal_shadow(dark: bool, t: f32) -> Shadow {
    Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, (if dark { 0.55 } else { 0.18 }) * t),
        offset: Vector::new(0.0, 18.0),
        blur_radius: 48.0,
    }
}

/// One quad of a shadow: `expand` pixels beyond the offset box, painted with `alpha`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ring {
    pub(crate) expand: f32,
    pub(crate) alpha: f32,
}

/// Shadow alpha `d` pixels outside the offset box, matching iced's falloff.
pub(crate) fn falloff(shadow: Shadow, d: f32) -> f32 {
    let b = shadow.blur_radius;
    if b <= 0.0 {
        return if d <= 0.0 { shadow.color.a } else { 0.0 };
    }
    let t = ((d.max(0.0) + b) / (2.0 * b)).clamp(0.0, 1.0);
    shadow.color.a * (1.0 - t * t * (3.0 - 2.0 * t))
}

/// Rings, innermost first, whose stacked coverage follows [`falloff`].
pub(crate) fn rings(shadow: Shadow) -> Vec<Ring> {
    if shadow.color.a <= 0.0 {
        return Vec::new();
    }
    let b = shadow.blur_radius.max(0.0);
    // Ring 0 is the box itself; ring k reaches k steps out.
    let n = (1..MAX_RINGS)
        .find(|&k| f32::from(k) * RING_STEP >= b)
        .unwrap_or(MAX_RINGS);
    let step = b / f32::from(n);
    // Wanted coverage per band, sampled mid-band, then zero beyond the last ring.
    let target: Vec<f32> = (0..=n)
        .map(|k| falloff(shadow, (f32::from(k) - 0.5).max(0.0) * step).min(0.999))
        .chain([0.0])
        .collect();
    // Coverage in band k is 1 - Π_{j>=k}(1 - a_j); solve from the outside in.
    (0..=n)
        .zip(target.windows(2))
        .map(|(k, pair)| Ring {
            expand: f32::from(k) * step,
            alpha: pair
                .first()
                .zip(pair.last())
                .map_or(0.0, |(here, outer)| 1.0 - (1.0 - here) / (1.0 - outer)),
        })
        .filter(|r| r.alpha > 0.001)
        .collect()
}

/// Paints `shadow` for a box at `bounds` with corner `radius`.
pub(crate) fn paint(renderer: &mut iced::Renderer, bounds: Rectangle, radius: f32, shadow: Shadow) {
    let base = bounds + shadow.offset;
    for ring in rings(shadow).iter().rev() {
        let e = ring.expand;
        let quad = Quad {
            bounds: Rectangle {
                x: base.x - e,
                y: base.y - e,
                width: base.width + 2.0 * e,
                height: base.height + 2.0 * e,
            },
            border: Border {
                radius: (radius + e).into(),
                ..Border::default()
            },
            ..Quad::default()
        };
        renderer.fill_quad(
            quad,
            Color {
                a: ring.alpha,
                ..shadow.color
            },
        );
    }
}

/// `content` drawn over a soft shadow of its bounds.
pub(crate) struct Shadowed<'a, M> {
    content: Element<'a, M>,
    shadow: Shadow,
    radius: f32,
}

/// Puts `shadow` under `content`, whose corners have `radius`.
pub(crate) fn shadowed<'a, M>(
    content: impl Into<Element<'a, M>>,
    shadow: Shadow,
    radius: f32,
) -> Shadowed<'a, M> {
    Shadowed {
        content: content.into(),
        shadow,
        radius,
    }
}

impl<M> std::fmt::Debug for Shadowed<'_, M> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Shadowed")
            .field("shadow", &self.shadow)
            .field("radius", &self.radius)
            .finish_non_exhaustive()
    }
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Shadowed<'_, M> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        match tree.children.first_mut() {
            Some(state) => self.content.as_widget_mut().layout(state, renderer, limits),
            None => layout::Node::new(Size::ZERO),
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        paint(renderer, layout.bounds(), self.radius, self.shadow);
        if let Some(state) = tree.children.first() {
            self.content
                .as_widget()
                .draw(state, renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        if let Some(state) = tree.children.first_mut() {
            self.content
                .as_widget_mut()
                .operate(state, layout, renderer, operation);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        if let Some(state) = tree.children.first_mut() {
            self.content.as_widget_mut().update(
                state, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        tree.children
            .first()
            .map_or(mouse::Interaction::None, |state| {
                self.content
                    .as_widget()
                    .mouse_interaction(state, layout, cursor, viewport, renderer)
            })
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        let state = tree.children.first_mut()?;
        self.content
            .as_widget_mut()
            .overlay(state, layout, renderer, viewport, translation)
    }
}

impl<'a, M: 'a> From<Shadowed<'a, M>> for Element<'a, M> {
    fn from(w: Shadowed<'a, M>) -> Self {
        Element::new(w)
    }
}
