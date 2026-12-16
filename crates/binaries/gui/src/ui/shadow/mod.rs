//! Soft drop shadows from stacked translucent quads, replacing `iced::Shadow`,
//! which tiny-skia redraws unclipped on every partial redraw until it turns black.
use crate::prelude::*;

use iced::advanced::Renderer as _;
use iced::advanced::layout::Layout;
use iced::advanced::renderer::{self, Quad};
use iced::{Border, Color, Element, Length, Rectangle, Shadow, Size, mouse};

use super::host::{Custom, Refs, host};

/// Pixels of blur each ring covers.
const RING_STEP: f32 = 4.0;
/// Upper bound on rings, so a wide blur stays cheap.
const MAX_RINGS: u16 = 12;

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

struct Shadowed {
    shadow: Shadow,
    radius: f32,
}

/// `content` drawn over a soft shadow of its bounds, whose corners have `radius`.
pub(crate) fn shadowed<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    shadow: Shadow,
    radius: f32,
) -> Element<'a, M> {
    host(Shadowed { shadow, radius }, vec![content.into()])
}

impl<M> Custom<M> for Shadowed {
    type State = ();

    fn state(&self) {}

    fn size_hint(&self, children: Refs<'_, '_, M>) -> Size<Length> {
        children
            .get(0)
            .map_or_else(|| Custom::size(self, children), |child| child.size_hint())
    }

    fn draw(
        &self,
        (): &(),
        children: Refs<'_, '_, M>,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        paint(renderer, layout.bounds(), self.radius, self.shadow);
        if let Some(child) = children.get(0) {
            child.draw(renderer, theme, style, layout, cursor, viewport);
        }
    }
}
