//! Focus adapter for controls with native pointer interaction.
use crate::prelude::*;

use std::mem::{Discriminant, discriminant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::{self, Id, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, overlay};
use iced::keyboard::{self, Key, key::Named};
use iced::{Border, Color, Element, Event, Length, Rectangle, Size, Vector, mouse};

use crate::app::Message;
use crate::theme::{FOCUS_WIDTH, HAIRLINE};

use super::focus_color;
use crate::ui::Spot;

/// A two-tone ring: neutral outline with a line of the surface inside, unlike selection.
#[derive(Clone, Copy, Debug)]
pub(in crate::ui) struct Ring {
    pub(in crate::ui) color: Color,
    pub(in crate::ui) gap: Color,
}

impl Ring {
    /// The ring on `surface`, preferring `color`.
    pub(in crate::ui) fn on(surface: Color, color: Color) -> Self {
        Self {
            color: focus_color(surface, color),
            gap: surface,
        }
    }
}

pub(in crate::ui) struct Focus<'a> {
    child: Element<'a, Message>,
    activate: Option<Message>,
    ring: Ring,
    radius: f32,
    id: Option<Id>,
    identity: Option<Identity>,
    spot: Option<Spot>,
}

#[derive(Clone, Eq, PartialEq)]
enum Identity {
    Named(Id, Discriminant<Message>),
    Static(String, Discriminant<Message>),
}

struct State {
    focused: bool,
    /// Whether the ring shows: keyboard focus only, not a pointer press.
    ring: bool,
    identity: Option<Identity>,
}

impl Focusable for State {
    fn is_focused(&self) -> bool {
        self.focused
    }

    fn focus(&mut self) {
        self.focused = true;
        self.ring = true;
    }

    fn unfocus(&mut self) {
        self.focused = false;
        self.ring = false;
    }
}

impl<'a> Focus<'a> {
    pub(in crate::ui) fn new(
        child: Element<'a, Message>,
        activate: Option<Message>,
        ring: Ring,
        radius: f32,
        id: Option<Id>,
        label: String,
    ) -> Self {
        let identity = activate.as_ref().map(|message| {
            id.clone().map_or_else(
                || Identity::Static(label, discriminant(message)),
                |id| Identity::Named(id, discriminant(message)),
            )
        });
        Self {
            child,
            activate,
            ring,
            radius,
            id,
            identity,
            spot: None,
        }
    }

    pub(in crate::ui) fn mark(mut self, spot: Spot) -> Self {
        self.spot = Some(spot);
        self
    }
}

impl Widget<Message, iced::Theme, iced::Renderer> for Focus<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            focused: false,
            ring: false,
            identity: self.identity.clone(),
        })
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.child)]
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        if state.identity == self.identity {
            tree.diff_children(std::slice::from_ref(&self.child));
        } else {
            // Native button state retains a press until release.
            state.focused = false;
            state.ring = false;
            state.identity = self.identity.clone();
            tree.children = self.children();
        }
    }

    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        tree.children.first_mut().map_or_else(
            || layout::Node::new(Size::ZERO),
            |state| self.child.as_widget_mut().layout(state, renderer, limits),
        )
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
        if let Some(child) = tree.children.first() {
            self.child
                .as_widget()
                .draw(child, renderer, theme, style, layout, cursor, viewport);
        }
        if tree.state.downcast_ref::<State>().ring
            && let Some(bounds) = layout.bounds().intersection(viewport)
        {
            renderer.with_layer(bounds, |renderer| {
                let outer = layout.bounds();
                for (bounds, color, width, radius) in [
                    (outer, self.ring.color, FOCUS_WIDTH, self.radius),
                    (
                        outer.shrink(FOCUS_WIDTH),
                        self.ring.gap,
                        HAIRLINE,
                        (self.radius - FOCUS_WIDTH).max(0.0),
                    ),
                ] {
                    renderer.fill_quad(
                        Quad {
                            bounds,
                            border: Border {
                                color,
                                width,
                                radius: radius.into(),
                            },
                            ..Quad::default()
                        },
                        Color::TRANSPARENT,
                    );
                }
            });
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        if self.activate.is_some() {
            operation.focusable(
                self.id.as_ref(),
                layout.bounds(),
                tree.state.downcast_mut::<State>(),
            );
        }
        if let Some(child) = tree.children.first_mut() {
            self.child
                .as_widget_mut()
                .operate(child, layout, renderer, operation);
        }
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
        // Set before the control can publish: a relayout may have made a new spot.
        if let Some(spot) = &self.spot {
            spot.set(layout.bounds());
        }
        let state = tree.state.downcast_mut::<State>();
        if let Some(message) = &self.activate {
            match event {
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                    let focused = cursor.is_over(layout.bounds()) && cursor.is_over(*viewport);
                    if state.focused != focused {
                        state.focused = focused;
                        state.ring = false;
                        shell.request_redraw();
                    }
                }
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key, repeat: false, ..
                }) if state.focused
                    && !shell.is_event_captured()
                    && matches!(key.as_ref(), Key::Named(Named::Space | Named::Enter)) =>
                {
                    shell.publish(message.clone());
                    shell.capture_event();
                    return;
                }
                _ => {}
            }
        }
        if let Some(child) = tree.children.first_mut() {
            self.child.as_widget_mut().update(
                child, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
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
        tree.children
            .first()
            .map_or(mouse::Interaction::None, |child| {
                self.child
                    .as_widget()
                    .mouse_interaction(child, layout, cursor, viewport, renderer)
            })
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.child.as_widget_mut().overlay(
            tree.children.first_mut()?,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
