//! One turn's place in the windowed transcript. An unbuilt turn holds its height and
//! keeps the widget state it had.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::rc::Rc;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::{self, Id, Operation};
use iced::advanced::{Clipboard, Shell, overlay};
use iced::widget::Space;
use iced::{Element, Event, Length, Rectangle, Size, Vector, mouse, window};

use crate::ui::host::{Custom, Kids, Refs, host};

use super::Frame;

/// Tells tests where a built turn is.
#[cfg(test)]
pub(crate) struct TurnMark(pub(crate) client_state::re_exports::TurnId);

struct Slot {
    frame: Rc<Frame>,
    index: usize,
}

/// The turn at `index`, built by `turn` only if the frame has it on screen.
pub(crate) fn slot<'a, M: 'a>(
    frame: &Rc<Frame>,
    index: usize,
    turn: impl FnOnce() -> Element<'a, M>,
) -> Element<'a, M> {
    let child = if frame.is_built(index) {
        turn()
    } else {
        Space::new().into()
    };
    let slot = Slot {
        frame: Rc::clone(frame),
        index,
    };
    host(slot, vec![child])
}

/// Finds out whether anything in the turn has keyboard focus.
struct Probe(bool);

impl Operation for Probe {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        self.0 |= state.is_focused();
    }
}

impl Slot {
    fn built(&self) -> bool {
        self.frame.is_built(self.index)
    }

    fn note_focus(&self, focused: bool) {
        let Some(&turn) = self.frame.turns.get(self.index) else {
            return;
        };
        let mut list = self.frame.list.borrow_mut();
        if focused {
            list.focus = Some(turn);
        } else if list.focus == Some(turn) {
            list.focus = None;
        }
    }
}

impl<M> Custom<M> for Slot {
    type State = ();

    fn state(&self) {}

    fn parked(&self, _: usize) -> bool {
        !self.built()
    }

    fn size(&self, _: Refs<'_, '_, M>) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        (): &mut (),
        mut children: Kids<'_, '_, M>,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let width = limits.max().width;
        self.frame.width.set(width.to_bits());
        let node = match children.get(0) {
            Some(mut turn) if self.built() => {
                let node = turn.layout(renderer, limits);
                if let Some(&id) = self.frame.turns.get(self.index) {
                    let measured = (node.size().height, width.to_bits());
                    self.frame.list.borrow_mut().measured.insert(id, measured);
                }
                node
            }
            _ => {
                let height = self.frame.laid.borrow().get(self.index).copied();
                layout::Node::new(Size::new(width, height.unwrap_or_default()))
            }
        };
        if let Some(height) = self.frame.laid.borrow_mut().get_mut(self.index) {
            *height = node.size().height;
        }
        node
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
        if self.built()
            && let Some(turn) = children.get(0)
        {
            turn.draw(renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn operate(
        &mut self,
        (): &mut (),
        mut children: Kids<'_, '_, M>,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        if self.built()
            && let Some(mut turn) = children.get(0)
        {
            #[cfg(test)]
            if let Some(&id) = self.frame.turns.get(self.index) {
                operation.custom(None, layout.bounds(), &mut TurnMark(id));
            }
            turn.operate(layout, renderer, operation);
        }
    }

    fn update(
        &mut self,
        (): &mut (),
        mut children: Kids<'_, '_, M>,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        if !self.built() {
            return;
        }
        let Some(mut turn) = children.get(0) else {
            return;
        };
        turn.update(event, layout, cursor, renderer, clipboard, shell, viewport);
        if matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
            let mut probe = Probe(false);
            turn.operate(layout, renderer, &mut probe);
            self.note_focus(probe.0);
        }
    }

    fn mouse_interaction(
        &self,
        (): &(),
        children: Refs<'_, '_, M>,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        children
            .get(0)
            .filter(|_| self.built())
            .map_or(mouse::Interaction::None, |turn| {
                turn.mouse_interaction(layout, cursor, viewport, renderer)
            })
    }

    fn overlay<'b>(
        &'b mut self,
        (): &'b mut (),
        children: Kids<'b, '_, M>,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        if !self.built() {
            return None;
        }
        children
            .into_iter()
            .next()?
            .overlay(layout, renderer, viewport, translation)
    }
}
