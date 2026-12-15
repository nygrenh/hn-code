//! Setup checklist for the selected master.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Element;
use iced::widget::column;

use crate::app::{App, LayerId, Message};
use crate::ui::{Action, ActionKind, ActionState, Ctx, Modal, ModalSize, Spacing};

use super::{OnbMsg, Step};

mod list;

fn onb(message: OnbMsg) -> Message {
    Message::Onboarding(message)
}

pub(crate) fn view(app: &App, ctx: Ctx, owner: LayerId) -> Element<'_, Message> {
    let facts = app.onboarding_facts();
    let mut body = column![].spacing(ctx.space(Spacing::Sm));
    if app.connection.masters.len() > 1 {
        let mut masters = column![].spacing(ctx.space(Spacing::Xxs));
        for master in &app.connection.masters {
            let selected = app.onboarding.selected == Some(master.id);
            let option = crate::wizard::choice_chip(
                ctx,
                crate::connection::master_subject(&master.label),
                selected,
                onb(OnbMsg::Select(owner, master.id)),
            );
            masters = masters.push(option);
        }
        body = body.push(crate::wizard::field(
            ctx,
            "Setup master",
            None::<&str>,
            None,
            masters,
        ));
    }
    for step in Step::ALL {
        body = body.push(list::item(app, &facts, ctx, owner, step));
    }
    let close = onb(OnbMsg::CloseChecklist(owner));
    Modal::new(
        ctx,
        "Setup",
        ModalSize::Large,
        body,
        [Action::new(
            if facts.selected {
                "Close"
            } else {
                "Continue without a master"
            },
            ActionKind::Secondary,
            ActionState::Enabled(close.clone()),
        )],
        Some(close),
    )
    .into()
}
