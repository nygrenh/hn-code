//! The wizard modal: pages, the done screen and the leave question.
use crate::prelude::*;

use crate::ui::Spacing;

use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::projects::CatalogMsg;
use crate::theme;
use crate::ui::{Ctx, Field, FieldState};
use crate::wizard::{Chrome, Nav, Submission, Surface, done_screen, frame, outline};

use super::{Kind, Leave, Page, Wizard, WizardMsg};

mod model;
mod policy;
mod project;
mod review;

pub(super) fn m(message: WizardMsg) -> Message {
    Message::Catalog(CatalogMsg::Wizard(message))
}

fn nav(nav: Nav) -> Message {
    m(WizardMsg::Nav(nav))
}

/// A labelled-field text input in the wizard's style.
pub(super) fn input<'a>(
    l: Ctx,
    hint: &'a str,
    value: &'a str,
    on: fn(String) -> WizardMsg,
) -> Element<'a, Message> {
    Field::new(
        l,
        hint,
        hint,
        value,
        FieldState::Editable(Box::new(move |s| m(on(s)))),
    )
    .quiet()
    .into()
}

/// The wizard, when open and not waiting behind the model page.
pub(crate) fn view<'a>(app: &'a App, l: Ctx) -> Option<Element<'a, Message>> {
    let w = app.layers.wizard()?;
    if matches!(w.flow.submission, Submission::Done) {
        return Some(
            crate::ui::Modal::new(
                l,
                w.kind.title(),
                crate::ui::ModalSize::Medium,
                done(app, l, w),
                [],
                None,
            )
            .into(),
        );
    }
    let body = match w.page() {
        Page::Folder | Page::Name | Page::Project => project::page(app, l, w),
        Page::Model => model::model(app, l, w),
        Page::Mode => model::mode(app, l, w),
        Page::Permissions => policy::permissions(app, l, w),
        Page::Wait => policy::wait(l, w),
        Page::Title => policy::title(l, w),
        Page::Review => review::review(app, l, w),
    };
    let primary = if w.page() == Page::Review {
        w.kind.action()
    } else {
        "Next"
    };
    let chrome = Chrome {
        title: w.kind.title(),
        flow: &w.flow,
        body,
        primary,
        blocked: app.wizard_blocked(w),
        cancel: Some("Cancel"),
        back: true,
        wrap: nav,
    };
    Some(frame(l, chrome, Surface::Overlay))
}

fn done<'a>(app: &'a App, l: Ctx, w: &'a Wizard) -> Element<'a, Message> {
    let project = |w: &Wizard| {
        w.project
            .and_then(|id| app.model.list.projects.iter().find(|p| p.id == id))
            .map_or_else(|| w.name_shown(), |p| p.name.clone())
    };
    let (headline, detail, action) = match w.kind {
        Kind::Project => (
            "Project added".to_owned(),
            format!("{} is ready. Next, start a session in it.", project(w)),
            "Start a session",
        ),
        Kind::Session => (
            "Your session is ready".to_owned(),
            format!("A new session was created in {}.", project(w)),
            "Open chat",
        ),
        Kind::Settings(_) => (
            "Settings saved".to_owned(),
            "They apply from the next message.".to_owned(),
            "Done",
        ),
    };
    let done = done_screen(l, headline, detail, action, nav(Nav::Primary));
    let mut col = column![container(done).height(Fill)]
        .spacing(Spacing::Md.pixels())
        .align_x(Center);
    if w.kind == Kind::Project {
        col = col.push(outline(l, "Not now", nav(Nav::Cancel)));
    }
    col.into()
}

/// The question shown when closing would leave something behind or unfinished.
pub(crate) fn leave_question(app: &App, l: Ctx) -> Element<'_, Message> {
    let Some(w) = app.layers.wizard() else {
        return iced::widget::Space::new().into();
    };
    let p = l.pal;
    let named = |id| {
        app.model
            .list
            .projects
            .iter()
            .find(|p| p.id == id)
            .map_or_else(|| w.name_shown(), |p| p.name.clone())
    };
    let mut lines = Vec::new();
    if w.busy() {
        lines.push(
            "hn-code is still waiting for the master. If you close now, what was already sent may still appear in your lists."
                .to_owned(),
        );
    } else {
        if let Some(project) = w.registered {
            lines.push(format!("The project {} was added.", named(project)));
        }
        if w.created.is_some() {
            lines.push("The session was created.".to_owned());
        }
        lines.push("Keep what exists, or remove it?".to_owned());
    }
    let mut buttons = row![Space::new().width(Fill)].spacing(Spacing::Md.pixels());
    buttons = buttons.push(outline(
        l,
        if w.busy() { "Keep waiting" } else { "Go back" },
        m(WizardMsg::Leave(Leave::Stay)),
    ));
    buttons = buttons.push(outline(
        l,
        if w.busy() { "Close anyway" } else { "Keep it" },
        m(WizardMsg::Leave(Leave::Keep)),
    ));
    if !w.busy() {
        buttons = buttons.push(outline(l, "Remove it", m(WizardMsg::Leave(Leave::Remove))));
    }
    let mut col = column![].spacing(Spacing::Sm.pixels());
    for line in lines {
        col = col.push(l.label(line, 13.0, p.text));
    }
    container(col.push(buttons).align_x(Center))
        .padding(Spacing::Md.pixels())
        .width(Fill)
        .style(theme::bordered(p, theme::alpha(p.amber, 0.14), theme::R_MD))
        .into()
}
