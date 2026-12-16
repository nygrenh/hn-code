//! Controls that appear while the pointer is over their content or one of them has focus.
use crate::prelude::*;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::{self, Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, mouse};

use crate::app::Message;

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
    /// The content, then the controls.
    parts: [Element<'a, Message>; 2],
    slot: Slot,
}

impl<'a> Reveal<'a> {
    pub(crate) fn new(
        content: impl Into<Element<'a, Message>>,
        actions: impl Into<Element<'a, Message>>,
        slot: Slot,
    ) -> Self {
        Self {
            parts: [content.into(), actions.into()],
            slot,
        }
    }
}

#[derive(Default)]
struct State {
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

impl Widget<Message, iced::Theme, iced::Renderer> for Reveal<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.parts.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.parts);
    }

    fn size(&self) -> Size<Length> {
        match self.slot {
            Slot::Corner { .. } => self.parts[0].as_widget().size(),
            Slot::Beside { .. } => Size::new(Length::Fill, Length::Shrink),
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let [content, actions] = &mut self.parts;
        let [content_tree, actions_tree] = tree.children.as_mut_slice() else {
            return layout::Node::new(Size::ZERO);
        };
        match self.slot {
            Slot::Corner { band } => {
                let body = content
                    .as_widget_mut()
                    .layout(content_tree, renderer, limits);
                let size = body.size();
                let controls = actions.as_widget_mut().layout(
                    actions_tree,
                    renderer,
                    &layout::Limits::new(Size::ZERO, size),
                );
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
                let controls =
                    actions
                        .as_widget_mut()
                        .layout(actions_tree, renderer, &limits.loose());
                let share = (width * BUBBLE_SHARE).min(width - controls.size().width - gap);
                let body = content.as_widget_mut().layout(
                    content_tree,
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
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let shown = tree.state.downcast_ref::<State>().shown || cursor.is_over(layout.bounds());
        let parts = self.parts.iter().zip(&tree.children).zip(layout.children());
        for (index, ((part, state), layout)) in parts.enumerate() {
            if index == 0 || shown {
                part.as_widget()
                    .draw(state, renderer, theme, style, layout, cursor, viewport);
            }
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for ((part, state), layout) in self
                .parts
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                part.as_widget_mut()
                    .operate(state, layout, renderer, operation);
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let mut probe = Probe(false);
        if let (Some(actions), Some(state), Some(at)) = (
            self.parts.get_mut(1),
            tree.children.get_mut(1),
            layout.children().nth(1),
        ) {
            actions
                .as_widget_mut()
                .operate(state, at, renderer, &mut probe);
        }
        let shown = probe.0 || cursor.is_over(layout.bounds());
        let state = tree.state.downcast_mut::<State>();
        if state.shown != shown {
            state.shown = shown;
            shell.request_redraw();
        }
        for (index, ((part, state), layout)) in self
            .parts
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
            .enumerate()
        {
            if index == 0 || shown || !is_pointer(event) {
                part.as_widget_mut().update(
                    state, event, layout, cursor, renderer, clipboard, shell, viewport,
                );
            }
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
        let shown = tree.state.downcast_ref::<State>().shown || cursor.is_over(layout.bounds());
        self.parts
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .enumerate()
            .filter(|(index, _)| *index == 0 || shown)
            .map(|(_, ((part, state), layout))| {
                part.as_widget()
                    .mouse_interaction(state, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        overlay::from_children(
            &mut self.parts,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a> From<Reveal<'a>> for Element<'a, Message> {
    fn from(reveal: Reveal<'a>) -> Self {
        Element::new(reveal)
    }
}
