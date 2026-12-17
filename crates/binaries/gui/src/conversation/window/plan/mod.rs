//! Which turns to build. Pure.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

/// Where the viewport sits over turns of `heights`, `spacing` apart below `base`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Span {
    pub(crate) base: f32,
    pub(crate) spacing: f32,
    pub(crate) viewport: f32,
    /// Built beyond each edge of the viewport.
    pub(crate) overscan: f32,
}

/// Each turn's top, then where a further one would start.
pub(crate) fn tops(heights: &[f32], base: f32, spacing: f32) -> Vec<f32> {
    let mut top = base;
    let mut tops = Vec::with_capacity(heights.len() + 1);
    tops.push(top);
    for height in heights {
        top += height + spacing;
        tops.push(top);
    }
    tops
}

/// The turns within `overscan` of the viewport at `offset` (`None` is the end), and `pins`.
pub(crate) fn window(
    heights: &[f32],
    offset: Option<f32>,
    span: Span,
    pins: impl IntoIterator<Item = usize>,
) -> Vec<bool> {
    let tops = tops(heights, span.base, span.spacing);
    let end = tops.last().copied().unwrap_or(span.base) - span.spacing + span.base;
    let offset = offset
        .unwrap_or(f32::INFINITY)
        .min(end - span.viewport)
        .max(0.0);
    let from = offset - span.overscan;
    let to = offset + span.viewport + span.overscan;
    let mut built: Vec<bool> = tops
        .iter()
        .zip(heights)
        .map(|(top, height)| top + height > from && *top < to)
        .collect();
    for pin in pins {
        if let Some(slot) = built.get_mut(pin) {
            *slot = true;
        }
    }
    built
}
