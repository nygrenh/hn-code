//! Wraps the transcript scrollable: holds its position through layout, and asks for
//! another view when the built turns no longer cover it.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::rc::Rc;

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::operation::Scrollable;
use iced::advanced::widget::{Id, Operation};
use iced::advanced::{Clipboard, Shell};
use iced::widget::operation::AbsoluteOffset;
use iced::{Element, Event, Rectangle, Vector, mouse, window};

use crate::ui::host::{Child, Custom, Kids, host};

use super::Frame;

struct Keeper<M> {
    frame: Rc<Frame>,
    moved: M,
}

/// `list` kept in place by `frame`; `moved` is sent when another view is due.
pub(crate) fn keeper<'a, M: Clone + 'a>(
    frame: Rc<Frame>,
    moved: M,
    list: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    host(Keeper { frame, moved }, vec![list.into()])
}

#[derive(Clone, Copy)]
struct Seen {
    offset: f32,
    viewport: f32,
    max: f32,
}

/// What the scrollable was last seen showing.
#[derive(Debug, Default)]
struct Shown {
    /// The list it showed; another session's offset says nothing about a move.
    list: usize,
    offset: f32,
    /// Follow changed during layout and no view has been asked for yet.
    unreported: bool,
}

/// Moves and reads the scrollable without walking its content.
struct Access {
    place: Option<f32>,
    seen: Option<Seen>,
}

impl Operation for Access {
    fn traverse(&mut self, _: &mut dyn FnMut(&mut dyn Operation)) {}

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        // Always absolute, so only a person or an operation moves it afterwards.
        if let Some(y) = self.place {
            state.scroll_to(AbsoluteOffset {
                x: None,
                y: Some(y),
            });
        }
        self.seen = Some(Seen {
            offset: translation.y,
            viewport: bounds.height,
            max: (content.height - bounds.height).max(0.0),
        });
    }
}

fn access<M>(
    list: &mut Child<'_, '_, M>,
    layout: Layout<'_>,
    renderer: &iced::Renderer,
    place: Option<f32>,
) -> Option<Seen> {
    let mut access = Access { place, seen: None };
    list.operate(layout, renderer, &mut access);
    if place.is_some() {
        // The translation passed with a move is from before it.
        access.place = None;
        list.operate(layout, renderer, &mut access);
    }
    access.seen
}

impl<M: Clone> Keeper<M> {
    fn id(&self) -> usize {
        Rc::as_ptr(&self.frame.list).addr()
    }

    /// Takes in a wheel, scrollbar or operation move since the list was last seen;
    /// `None` without one, else whether it changed follow.
    fn take_move(&self, shown: &Shown, seen: Seen) -> Option<bool> {
        // Content that shrank under the offset clamps it; that is no move.
        let clamped = seen.offset < shown.offset && seen.offset >= seen.max - 0.5;
        if shown.list != self.id() || (seen.offset - shown.offset).abs() <= 0.5 || clamped {
            return None;
        }
        let anchor = self.frame.capture(seen.offset, seen.viewport);
        let mut state = self.frame.list.borrow_mut();
        let followed = state.follow;
        state.scrolled(shown.offset, seen.offset, seen.max);
        state.anchor = anchor;
        Some(state.follow != followed)
    }

    /// Puts the laid out list where its state says.
    fn settle(
        &self,
        shown: &mut Shown,
        list: &mut Child<'_, '_, M>,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
    ) {
        let viewport = layout.bounds().height;
        if viewport <= 0.0 {
            return;
        }
        let Some(before) = access(list, layout, renderer, None) else {
            return;
        };
        // An operation may run between two layouts without an event in between.
        shown.unreported |= self.take_move(shown, before) == Some(true);
        let (pinned, anchor, offset) = {
            let state = self.frame.list.borrow();
            (state.follow && state.pinned, state.anchor, state.offset)
        };
        let held = (!pinned)
            .then(|| anchor.and_then(|anchor| self.frame.resolve(anchor)))
            .flatten();
        let target = if pinned {
            before.max
        } else {
            held.map_or(offset, |(target, _)| target)
        };
        let Some(seen) = access(list, layout, renderer, Some(target)) else {
            return;
        };
        // A clamped position is taken afresh, or later growth would jump back to it.
        let anchor = held
            .filter(|(target, _)| (target - seen.offset).abs() <= 1.0)
            .map(|(_, anchor)| anchor)
            .or_else(|| self.frame.capture(seen.offset, viewport));
        let mut state = self.frame.list.borrow_mut();
        state.offset = seen.offset;
        state.viewport = viewport;
        state.anchor = anchor;
        shown.list = self.id();
        shown.offset = seen.offset;
    }
}

impl<M: Clone> Custom<M> for Keeper<M> {
    type State = Shown;

    fn state(&self) -> Shown {
        Shown::default()
    }

    fn layout(
        &mut self,
        shown: &mut Shown,
        mut children: Kids<'_, '_, M>,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let Some(mut list) = children.get(0) else {
            return layout::Node::new(iced::Size::ZERO);
        };
        let node = list.layout(renderer, limits);
        self.settle(shown, &mut list, Layout::new(&node), renderer);
        node
    }

    fn update(
        &mut self,
        shown: &mut Shown,
        mut children: Kids<'_, '_, M>,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let Some(mut list) = children.get(0) else {
            return;
        };
        list.update(event, layout, cursor, renderer, clipboard, shell, viewport);
        let Some(seen) = access(&mut list, layout, renderer, None) else {
            return;
        };
        let moved = self.take_move(shown, seen);
        shown.offset = seen.offset;
        let redraw = matches!(event, Event::Window(window::Event::RedrawRequested(_)));
        // Within the overscan the built turns still cover the list, so no view is due.
        let reach = self.frame.span.overscan / 2.0;
        let stale =
            (moved.is_some() || redraw) && self.frame.stale(seen.offset, seen.viewport, reach);
        let flipped = moved == Some(true) || std::mem::take(&mut shown.unreported);
        if stale || flipped {
            shell.publish(self.moved.clone());
        }
    }
}
