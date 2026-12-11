//! The Setup checklist: one line per setup step with its state.
use crate::prelude::*;

use crate::ui::Spacing;

use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::theme;
use crate::ui::{Ctx, SEMIBOLD};
use crate::wizard::{outline, solid};

use super::super::OnbMsg;
use super::super::facts::{Status, Step, checklist, derive};
use super::{mark, onb};

const fn describe(step: Step) -> (&'static str, &'static str) {
    match step {
        Step::Master => (
            "Connect a master",
            "The program that runs your sessions and keeps your model keys.",
        ),
        Step::Device => ("Name this device", "Shown in the master's list of devices."),
        Step::Model => ("Add a model", "The AI provider and key sessions use."),
        Step::Project => ("Add a project", "A Git repository sessions work in."),
        _ => (
            "Start a session",
            "One conversation with a model, in a project.",
        ),
    }
}

pub(super) fn checklist_page<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let p = l.pal;
    let facts = app.onboarding_facts();
    let mut col =
        column![l.label("Setup", 20.0, p.text).font(SEMIBOLD)].spacing(Spacing::Md.pixels());
    for (step, status) in checklist(&facts) {
        let (title, detail) = describe(step);
        let color = match status {
            Status::Done => p.green,
            Status::Todo => p.amber,
            Status::Unknown => p.faint,
        };
        let line = row![
            l.label(mark(status), 16.0, color).width(22),
            column![l.label(title, 14.0, p.text), l.label(detail, 12.0, p.muted)]
                .spacing(Spacing::Xs.pixels()),
        ]
        .spacing(Spacing::Md.pixels())
        .align_y(Center);
        col = col.push(
            container(line)
                .padding(Spacing::Md.pixels())
                .width(Fill)
                .style(theme::bordered(p, p.raised, theme::R_MD)),
        );
    }
    let incomplete = derive(&facts).0 != Step::Done;
    let mut buttons = row![Space::new().width(Fill)].spacing(Spacing::Md.pixels());
    buttons = buttons.push(outline(l, "Close", onb(OnbMsg::CloseChecklist)));
    if incomplete {
        buttons = buttons.push(solid(l, "Continue setup", Some(onb(OnbMsg::Resume))));
    }
    col.push(Space::new().height(Fill))
        .push(buttons)
        .height(Fill)
        .into()
}
