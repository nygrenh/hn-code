//! The title strip of a pane: name, context and actions.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Length};

use crate::app::Message;
use crate::theme::{self, Control, HAIRLINE, Type};

use super::{Action, ActionBar, Ctx, Line, SEMIBOLD, Spacing};

pub(crate) struct PaneHeader {
    title: String,
    subtitle: Option<String>,
    actions: Vec<Action>,
}

impl PaneHeader {
    pub(crate) fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            actions: Vec::new(),
        }
    }

    /// Context such as the project path, dropped in compact windows.
    pub(crate) fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Without a subtitle, actions that do not fit move into a menu.
    pub(crate) fn actions(mut self, actions: impl IntoIterator<Item = Action>) -> Self {
        self.actions = actions.into_iter().collect();
        self
    }

    pub(crate) fn view<'a>(self, ctx: Ctx) -> Element<'a, Message> {
        let p = ctx.pal;
        let height = ctx.control(Control::Lg);
        let title = Line::new(ctx, self.title).font(SEMIBOLD);
        let content: Element<'a, Message> = match self.subtitle.filter(|_| !ctx.compact) {
            None => ActionBar::new(ctx, title, self.actions).into(),
            Some(subtitle) => {
                let mut line = row![
                    title,
                    Line::new(ctx, subtitle)
                        .size(Type::Small)
                        .color(p.muted)
                        .width(Length::Fill),
                ]
                .spacing(ctx.space(Spacing::Md))
                .align_y(Center);
                for action in self.actions {
                    line = line.push(action.view(ctx));
                }
                line.into()
            }
        };
        column![
            container(content)
                .padding(iced::padding::horizontal(ctx.space(Spacing::Md)))
                .height(height)
                .center_y(height),
            container(Space::new())
                .width(Length::Fill)
                .height(HAIRLINE)
                .style(theme::flat(p.border)),
        ]
        .width(Length::Fill)
        .into()
    }
}
