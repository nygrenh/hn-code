//! Controls that appear while the pointer is over their content or one of them has focus.
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::{self, Operation};
use iced::advanced::{Clipboard, Shell, overlay};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, mouse};

use crate::app::Message;
use crate::ui::host::{Custom, Kids, Refs, host};

/// Share of the available width a bubble may take.
const BUBBLE_SHARE: f32 = 0.7;

/// Where the controls sit relative to the content.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Slot {
    /// At the end of the content's last line, centred in a row `band` tall.
    Corner { band: f32 },
    /// Left of a right-aligned content that takes at most [`BUBBLE_SHARE`] of the width.
    Beside { gap: f32 },
}

pub(crate) struct Reveal<'a> {
    content: Element<'a, Message>,
    actions: Element<'a, Message>,
    slot: Slot,
}

impl<'a> Reveal<'a> {
    pub(crate) fn new(
        content: impl Into<Element<'a, Message>>,
        actions: impl Into<Element<'a, Message>>,
        slot: Slot,
    ) -> Self {
        Self {
            content: content.into(),
            actions: actions.into(),
            slot,
        }
    }
}

impl<'a> From<Reveal<'a>> for Element<'a, Message> {
    fn from(reveal: Reveal<'a>) -> Self {
        host(Place(reveal.slot), vec![reveal.content, reveal.actions])
    }
}

/// The host's children are the content, then the controls.
struct Place(Slot);

#[derive(Default)]
pub(crate) struct State {
    /// Whether the controls showed at the last event.
    shown: bool,
}

/// Finds out whether anything inside has keyboard focus.
struct Probe(bool);

impl Operation for Probe {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(&mut self, _: Option<&widget::Id>, _: Rectangle, state: &mut dyn Focusable) {
        self.0 |= state.is_focused();
    }
}

fn is_pointer(event: &Event) -> bool {
    matches!(event, Event::Mouse(_) | Event::Touch(_))
}

impl Custom<Message> for Place {
    type State = State;

    fn state(&self) -> State {
        State::default()
    }

    fn size(&self, children: Refs<'_, '_, Message>) -> Size<Length> {
        match (self.0, children.get(0)) {
            (Slot::Corner { .. }, Some(content)) => content.size(),
            _ => Size::new(Length::Fill, Length::Shrink),
        }
    }

    fn layout(
        &mut self,
        _: &mut State,
        children: Kids<'_, '_, Message>,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let mut children = children.into_iter();
        let (Some(mut content), Some(mut actions)) = (children.next(), children.next()) else {
            return layout::Node::new(Size::ZERO);
        };
        match self.0 {
            Slot::Corner { band } => {
                let body = content.layout(renderer, limits);
                let size = body.size();
                let controls = actions.layout(renderer, &layout::Limits::new(Size::ZERO, size));
                let at = Point::new(
                    (size.width - controls.size().width).max(0.0),
                    (size.height
                        - band.max(controls.size().height) / 2.0
                        - controls.size().height / 2.0)
                        .max(0.0),
                );
                layout::Node::with_children(size, vec![body, controls.move_to(at)])
            }
            Slot::Beside { gap } => {
                let width = limits.max().width;
                let controls = actions.layout(renderer, &limits.loose());
                let share = (width * BUBBLE_SHARE).min(width - controls.size().width - gap);
                let body = content.layout(
                    renderer,
                    &layout::Limits::new(
                        Size::ZERO,
                        Size::new(share.max(0.0), limits.max().height),
                    ),
                );
                let height = body.size().height.max(controls.size().height);
                let body_at = Point::new(width - body.size().width, height - body.size().height);
                let controls_at = Point::new(
                    (body_at.x - gap - controls.size().width).max(0.0),
                    height - controls.size().height,
                );
                layout::Node::with_children(
                    Size::new(width, height),
                    vec![body.move_to(body_at), controls.move_to(controls_at)],
                )
            }
        }
    }

    fn draw(
        &self,
        state: &State,
        children: Refs<'_, '_, Message>,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let shown = state.shown || cursor.is_over(layout.bounds());
        for (index, (part, layout)) in children.iter().zip(layout.children()).enumerate() {
            if index == 0 || shown {
                part.draw(renderer, theme, style, layout, cursor, viewport);
            }
        }
    }

    fn operate(
        &mut self,
        _: &mut State,
        mut children: Kids<'_, '_, Message>,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for (mut part, layout) in children.iter_mut().zip(layout.children()) {
                part.operate(layout, renderer, operation);
            }
        });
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
        let mut probe = Probe(false);
        if let (Some(mut actions), Some(at)) = (children.get(1), layout.children().nth(1)) {
            actions.operate(at, renderer, &mut probe);
        }
        let shown = probe.0 || cursor.is_over(layout.bounds());
        if state.shown != shown {
            state.shown = shown;
            shell.request_redraw();
        }
        for (index, (mut part, layout)) in children.iter_mut().zip(layout.children()).enumerate() {
            if index == 0 || shown || !is_pointer(event) {
                part.update(event, layout, cursor, renderer, clipboard, shell, viewport);
            }
        }
    }

    fn mouse_interaction(
        &self,
        state: &State,
        children: Refs<'_, '_, Message>,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let shown = state.shown || cursor.is_over(layout.bounds());
        children
            .iter()
            .zip(layout.children())
            .enumerate()
            .filter(|(index, _)| *index == 0 || shown)
            .map(|(_, (part, layout))| part.mouse_interaction(layout, cursor, viewport, renderer))
            .max()
            .unwrap_or_default()
    }

    fn overlay<'b>(
        &'b mut self,
        _: &'b mut State,
        children: Kids<'b, '_, Message>,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let layers: Vec<_> = children
            .into_iter()
            .zip(layout.children())
            .filter_map(|(part, layout)| part.overlay(layout, renderer, viewport, translation))
            .collect();
        (!layers.is_empty()).then(|| overlay::Group::with_children(layers).overlay())
    }
}
