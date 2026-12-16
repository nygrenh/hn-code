//! The user's message: a right-aligned bubble whose actions appear on hover or focus.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Element;
use iced::widget::{container, row};

use crate::app::Message;
use crate::theme::{self, Radius};

use super::{Action, ActionKind, ActionState, Ctx, Reveal, Slot, Spacing, Tip, TipPosition};
use crate::icons::Icon;

/// An icon-only action for [`bubble`].
pub(crate) struct BubbleAction {
    pub(crate) icon: Icon,
    pub(crate) tip: &'static str,
    pub(crate) state: ActionState,
    pub(crate) id: Option<String>,
}

/// `content` in a filled bubble at the right edge, with `actions` to its left.
pub(crate) fn bubble<'a>(
    ctx: Ctx,
    content: impl Into<Element<'a, Message>>,
    actions: impl IntoIterator<Item = BubbleAction>,
) -> Element<'a, Message> {
    let p = ctx.pal;
    let body = container(content)
        .padding([ctx.space(Spacing::Sm), ctx.space(Spacing::Lg)])
        .style(theme::pill(p.raised, ctx.radius(Radius::Xl)));
    let controls = row(actions.into_iter().map(|action| {
        let mut button = Action::icon_only(
            action.icon,
            Tip::new(action.tip).position(TipPosition::Top),
            ActionKind::Ghost,
            action.state,
        );
        if let Some(id) = action.id {
            button = button.id(id);
        }
        button.view(ctx)
    }))
    .spacing(ctx.space(Spacing::Xxs));
    Reveal::new(
        body,
        controls,
        Slot::Beside {
            gap: ctx.space(Spacing::Sm),
        },
    )
    .into()
}
