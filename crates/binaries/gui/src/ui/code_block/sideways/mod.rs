//! Horizontal scroll that leaves vertical wheel movement to the surrounding scroll.
use crate::prelude::*;

use iced::advanced::layout::Layout;
use iced::advanced::{Clipboard, Shell};
use iced::widget::{container, scrollable};
use iced::{Element, Event, Length, Rectangle, keyboard, mouse};

use crate::app::Message;
use crate::ui::host::{Custom, Kids, host};

use super::super::{Ctx, Spacing};

struct Sideways;

#[derive(Default)]
pub(crate) struct State {
    shift: bool,
}

/// Whether a wheel movement belongs to the outer scroll.
fn vertical(delta: mouse::ScrollDelta, shift: bool) -> bool {
    let (mouse::ScrollDelta::Lines { x, y } | mouse::ScrollDelta::Pixels { x, y }) = delta;
    !shift && y.abs() >= x.abs()
}

impl Custom<Message> for Sideways {
    type State = State;

    fn state(&self) -> State {
        State::default()
    }

    fn update(
        &mut self,
        state: &mut State,
        mut children: Kids<'_, '_, Message>,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.shift = modifiers.shift();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta })
                if vertical(*delta, state.shift) =>
            {
                return;
            }
            _ => {}
        }
        if let Some(mut child) = children.get(0) {
            child.update(event, layout, cursor, renderer, clipboard, shell, viewport);
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "implements the shared sideways scroll"
)]
pub(super) fn scroll<'a>(ctx: Ctx, body: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    let bar = scrollable::Scrollbar::new()
        .width(ctx.space(Spacing::Sm))
        .scroller_width(ctx.space(Spacing::Sm));
    let content = scrollable(container(body))
        .direction(scrollable::Direction::Horizontal(bar))
        .width(Length::Fill)
        .style(crate::theme::scrollbar(ctx.pal));
    host(Sideways, vec![content.into()])
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;

    #[test]
    fn only_sideways_movement_reaches_the_block() {
        let lines = |x, y| mouse::ScrollDelta::Lines { x, y };
        assert!(vertical(lines(0.0, -1.0), false));
        assert!(!vertical(lines(-1.0, 0.0), false));
        assert!(!vertical(lines(0.0, -1.0), true));
    }
}
