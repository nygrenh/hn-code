//! Rows of one height, of which only those in view are built.
use crate::prelude::*;

use std::ops::Range;

use iced::widget::{Space, column, container};
use iced::{Element, Length};

use crate::app::Message;

/// Rows built beyond each edge, so that a scroll does not show a gap before the next rebuild.
const OVERSCAN: usize = 8;

/// The visible part of a scrolled column.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Viewed {
    pub(crate) offset: f32,
    pub(crate) height: f32,
}

/// The rows of `count` to build for `viewed`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "row counts are small and the float casts saturate"
)]
fn window(count: usize, height: f32, viewed: Viewed) -> Range<usize> {
    let shown = (viewed.height / height).ceil() as usize + 1;
    // A list that became shorter may still have its old offset.
    let first = ((viewed.offset / height) as usize).min(count.saturating_sub(shown));
    let end = (first + shown).saturating_add(OVERSCAN).min(count);
    first.saturating_sub(OVERSCAN)..end
}

/// Lays out `count` rows of `height`, building only those near `viewed`.
#[expect(
    clippy::cast_precision_loss,
    reason = "offsets lose less than a pixel at the sizes shown"
)]
pub(crate) fn uniform_rows<'a>(
    count: usize,
    height: f32,
    viewed: Viewed,
    row: impl Fn(usize) -> Element<'a, Message>,
) -> Element<'a, Message> {
    let built = window(count, height, viewed);
    let space = |rows: usize| Space::new().height(rows as f32 * height);
    let (above, below) = (built.start, count - built.end);
    let rows = built.map(|at| {
        let row = container(row(at)).height(height).width(Length::Fill);
        (at, row.clip(true).into())
    });
    column![
        space(above),
        super::keyed_column(rows).width(Length::Fill),
        space(below)
    ]
    .width(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::{Viewed, window};

    #[test]
    fn only_rows_near_the_view_are_built_also_after_the_list_became_shorter() {
        let at = |count, offset| {
            let viewed = Viewed {
                offset,
                height: 100.0,
            };
            window(count, 10.0, viewed)
        };
        assert_eq!(at(1_000, 0.0), 0..19);
        assert_eq!(at(1_000, 5_000.0), 492..519);
        assert_eq!(at(1_000, 9_900.0), 981..1_000);
        assert_eq!(at(20, 9_900.0), 1..20);
        assert_eq!(at(0, 50.0), 0..0);
    }
}
