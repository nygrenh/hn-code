//! The host never reads state another widget created.
use crate::prelude::*;

use iced::advanced::renderer;
use iced::widget::{keyed_column, text};
use iced::{Color, Element, Font, Pixels, Size, mouse};
use iced_runtime::user_interface::{Cache, UserInterface};

use super::{Custom, host};

struct Holds<S>(S);

impl<S: Clone + 'static> Custom<()> for Holds<S> {
    type State = S;

    fn state(&self) -> S {
        self.0.clone()
    }
}

/// iced's keyed column hands a row's tree to the new row unchecked. A host
/// survives that; stateful iced widgets do not, hence `ui::keyed_column`.
#[expect(
    clippy::disallowed_methods,
    reason = "the unprotected column is what is under test"
)]
#[test]
fn a_raw_keyed_column_cannot_hand_a_host_foreign_state() {
    let rows: [Element<'static, ()>; 3] = [
        text("plain").into(),
        host(Holds(1_u8), vec![text("a").into()]),
        host(Holds("b"), vec![text("b").into()]),
    ];
    let mut renderer =
        iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(Font::DEFAULT, Pixels(14.0)));
    let mut cache = Cache::default();
    for row in rows {
        let mut ui = UserInterface::build(
            keyed_column(vec![(1_u8, row)]),
            Size::new(200.0, 80.0),
            cache,
            &mut renderer,
        );
        ui.draw(
            &mut renderer,
            &iced::Theme::Dark,
            &renderer::Style {
                text_color: Color::WHITE,
            },
            mouse::Cursor::Unavailable,
        );
        cache = ui.into_cache();
    }
}
