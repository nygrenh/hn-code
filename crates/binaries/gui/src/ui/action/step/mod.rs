//! Cyclic keyboard traversal of the active widget tree.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::advanced::widget::{
    Id, Operation,
    operation::{self, Focusable, Outcome, Scrollable, focusable, scrollable},
};
use iced::{Rectangle, Vector};

/// Moves keyboard focus and wraps in either direction.
pub(crate) fn focus_step<M: Send + 'static>(forward: bool) -> iced::Task<M> {
    iced::advanced::widget::operate(step(forward)).discard()
}

/// Focuses a named control and scrolls it into view when needed.
pub(crate) fn focus_control<M: Send + 'static>(id: impl Into<Id>) -> iced::Task<M> {
    iced::advanced::widget::operate(control(id.into())).discard()
}

pub(crate) fn control(id: Id) -> impl Operation {
    Step {
        target: Some(Target::Id(id)),
        ..Step::default()
    }
}

pub(crate) fn step(forward: bool) -> impl Operation {
    operation::then(focusable::count(), if forward { next } else { previous })
}

fn next(count: focusable::Count) -> Step {
    let target = (count.total > 0).then(|| {
        count
            .focused
            .map_or(0, |current| (current + 1) % count.total)
    });
    Step {
        target: target.map(Target::Index),
        ..Step::default()
    }
}

fn previous(count: focusable::Count) -> Step {
    let target = count.total.checked_sub(1).map(|last| {
        count
            .focused
            .and_then(|current| current.checked_sub(1))
            .unwrap_or(last)
    });
    Step {
        target: target.map(Target::Index),
        ..Step::default()
    }
}

struct Scope {
    id: Id,
    bounds: Rectangle,
    translation: Vector,
}

impl Scope {
    fn reveal(&self, field: Rectangle) -> Option<(Id, f32)> {
        let top = self.bounds.y + self.translation.y;
        let bottom = top + self.bounds.height;
        let end = field.y + field.height;
        let delta = if field.y < top {
            field.y - top
        } else if end > bottom {
            end - bottom
        } else {
            return None;
        };
        Some((self.id.clone(), delta))
    }
}

enum Target {
    Index(usize),
    Id(Id),
}

#[derive(Default)]
struct Step {
    target: Option<Target>,
    next: usize,
    pending: Option<Scope>,
    active: Option<Scope>,
    reveal: Option<(Id, f32)>,
}

impl Operation for Step {
    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        let focused = match &self.target {
            None => false,
            Some(Target::Index(index)) => *index == self.next,
            Some(Target::Id(target)) => id == Some(target),
        };
        if focused {
            state.focus();
            self.reveal = self
                .active
                .as_ref()
                .and_then(|scroll| scroll.reveal(bounds));
        } else {
            state.unfocus();
        }
        self.next += 1;
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        self.pending = id.cloned().map(|id| Scope {
            id,
            bounds,
            translation,
        });
    }

    fn traverse(&mut self, widgets: &mut dyn FnMut(&mut dyn Operation)) {
        if let Some(scroll) = self.pending.take() {
            let outer = self.active.replace(scroll);
            widgets(self);
            self.active = outer;
        } else {
            widgets(self);
        }
    }

    fn finish(&self) -> Outcome<()> {
        self.reveal.as_ref().map_or(Outcome::None, |(id, y)| {
            Outcome::Chain(Box::new(scrollable::scroll_by(
                id.clone(),
                scrollable::AbsoluteOffset { x: 0.0, y: *y },
            )))
        })
    }
}
