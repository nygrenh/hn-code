//! A viewport-capped overlay that only displays text.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay::Overlay;
use iced::advanced::renderer;
use iced::{Point, Rectangle, Size, mouse};

use crate::app::Message;
use crate::ui::host::Child;

pub(super) struct PassiveTip<'a, 'b> {
    pub(super) content: Child<'a, 'b, Message>,
    pub(super) anchor: Rectangle,
    pub(super) gap: f32,
}

impl Overlay<Message, iced::Theme, iced::Renderer> for PassiveTip<'_, '_> {
    fn layout(&mut self, renderer: &iced::Renderer, window: Size) -> layout::Node {
        let limits = layout::Limits::new(Size::ZERO, window);
        let node = self.content.layout(renderer, &limits);
        let size = node.size();
        let below = self.anchor.y + self.anchor.height + self.gap;
        let y = if below + size.height <= window.height {
            below
        } else {
            self.anchor.y - size.height - self.gap
        };
        let x = self
            .anchor
            .x
            .clamp(0.0, (window.width - size.width).max(0.0));
        node.move_to(Point::new(
            x,
            y.clamp(0.0, (window.height - size.height).max(0.0)),
        ))
    }

    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
    ) {
        self.content.draw(
            renderer,
            theme,
            style,
            layout,
            mouse::Cursor::Unavailable,
            &layout.bounds(),
        );
    }

    fn operate(
        &mut self,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.content.operate(layout, renderer, operation);
    }
}
