//! Focus placement in a wizard body.
use crate::prelude::*;

use iced::advanced::layout::Layout;
use iced::advanced::widget;
use iced::advanced::widget::operation::Focusable;
use iced::{Element, Rectangle};

use crate::ui::host::{Custom, Kids, host};

/// Marks where a wizard's body starts in the widget tree.
#[derive(Debug)]
struct Anchor;

struct Anchored;

/// Wraps `content` so [`focus_first`] can find the wizard under any other
/// focusable widget (sidebar search, composer) the window holds.
pub(crate) fn anchored<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    host(Anchored, vec![content.into()])
}

impl<M> Custom<M> for Anchored {
    type State = ();

    fn state(&self) {}

    fn operate(
        &mut self,
        (): &mut (),
        mut children: Kids<'_, '_, M>,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        operation.custom(None, layout.bounds(), &mut Anchor);
        if let Some(mut child) = children.get(0) {
            child.operate(layout, renderer, operation);
        }
    }
}

/// Focuses the first focusable widget after the anchor and unfocuses every
/// other; without an anchor it only unfocuses.
struct FocusAfterAnchor {
    seen: bool,
    done: bool,
}

impl widget::Operation<()> for FocusAfterAnchor {
    fn custom(
        &mut self,
        _id: Option<&widget::Id>,
        _bounds: Rectangle,
        state: &mut dyn std::any::Any,
    ) {
        if state.is::<Anchor>() {
            self.seen = true;
        }
    }

    fn focusable(
        &mut self,
        _id: Option<&widget::Id>,
        _bounds: Rectangle,
        state: &mut dyn Focusable,
    ) {
        if self.seen && !self.done {
            self.done = true;
            state.focus();
        } else {
            state.unfocus();
        }
    }

    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn widget::Operation<()>)) {
        operate(self);
    }
}

/// Focuses the first field of the wizard on screen, whatever else holds focus.
pub(crate) fn focus_first<M: Send + 'static>() -> iced::Task<M> {
    iced::advanced::widget::operate(FocusAfterAnchor {
        seen: false,
        done: false,
    })
    .discard()
}
