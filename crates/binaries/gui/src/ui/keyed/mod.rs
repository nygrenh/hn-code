//! Keyed columns whose rows may change widget type under the same key.
#![expect(
    clippy::disallowed_methods,
    reason = "the one wrapper around iced's keyed column"
)]
use crate::prelude::*;

use iced::Element;
use iced::widget::keyed;

use super::host::{Custom, host};

/// Keyed diffing skips the tag check, so every row gets the same root widget.
struct Row;

impl<M> Custom<M> for Row {
    type State = ();

    fn state(&self) {}
}

/// [`iced::widget::keyed_column`] with each row in its own diff boundary.
pub(crate) fn keyed_column<'a, K: Copy + PartialEq + 'static, M: 'a>(
    rows: impl IntoIterator<Item = (K, Element<'a, M>)>,
) -> keyed::Column<'a, K, M> {
    iced::widget::keyed_column(
        rows.into_iter()
            .map(|(key, row)| (key, host(Row, vec![row]))),
    )
}
