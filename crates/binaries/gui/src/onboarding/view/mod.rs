//! The full-window setup flow and the Setup checklist.
use crate::prelude::*;

use crate::ui::Spacing;

use iced::widget::{Space, column, container, row};
use iced::{Element, Fill};

use crate::app::{App, Message};
use crate::connection::{
    ConnMsg, Opts, connect_form, connect_primary, master_place, master_subject,
};
use crate::theme;
use crate::ui::{Ctx, Field, FieldState, SEMIBOLD};
use crate::wizard::{Chrome, Nav, Surface, done_screen, field, frame, outline};

use super::facts::{Status, Step};
use super::{Hold, OnbMsg, Screen};

mod list;

const TITLE: &str = "Set up hn-code";

fn nav(nav: Nav) -> Message {
    Message::Onboarding(OnbMsg::Nav(nav))
}

fn onb(message: OnbMsg) -> Message {
    Message::Onboarding(message)
}

/// The window content while setup shows; empty when it does not.
pub(crate) fn view<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    view_of(app, l, app.onboarding_screen())
}

/// The content of `screen`, whatever the runtime state.
pub(crate) fn view_of<'a>(app: &'a App, l: Ctx, screen: Screen) -> Element<'a, Message> {
    let p = l.pal;
    let page = match screen {
        Screen::Step(step, hold) => step_page(app, l, step, hold),
        Screen::Done => done_page(app, l),
        Screen::Checklist => list::checklist_page(app, l),
        Screen::Hidden => Space::new().into(),
    };
    container(
        container(page)
            .max_width(680)
            .padding(Spacing::Xl.pixels())
            .height(Fill),
    )
    .center_x(Fill)
    .width(Fill)
    .height(Fill)
    .style(theme::flat(p.bg))
    .into()
}

fn done_page<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let master = app
        .onboarding_facts()
        .primary
        .map_or_else(String::new, |m| m.label);
    let detail = format!(
        "{} is connected, a model is ready and your first session exists.",
        master_subject(&master)
    );
    done_screen(
        l,
        "You are ready to chat".into(),
        detail,
        "Open chat",
        onb(OnbMsg::OpenChat),
    )
}

fn step_page<'a>(app: &'a App, l: Ctx, step: Step, hold: Option<Hold>) -> Element<'a, Message> {
    let (body, primary) = match step {
        Step::Master => (
            master_body(app, l),
            app.layers.add_draft().map_or("Connect", connect_primary),
        ),
        Step::Device => (device_body(app, l), "Continue"),
        other => (
            handoff_body(app, l, other, hold),
            match other {
                Step::Model => "Add a model",
                Step::Project => "Add a project",
                _ => "Start a session",
            },
        ),
    };
    let can_skip = !app.connection.masters.is_empty();
    frame(
        l,
        Chrome {
            title: TITLE,
            flow: &app.onboarding.flow,
            body,
            primary,
            blocked: app.onboarding_blocked(step, hold),
            cancel: can_skip.then_some("Skip for now"),
            back: false,
            wrap: nav,
        },
        Surface::Window,
    )
}

fn master_body<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let c = &app.connection;
    let opts = Opts {
        device: false,
        explain: true,
        enter: false,
    };
    let Some(add) = app.layers.add_draft() else {
        return Space::new().into();
    };
    let mut col = column![connect_form(l, c, add, opts)].spacing(Spacing::Md.pixels());
    if let Some((severity, wording)) = c.feedback_wording() {
        col = col.push(crate::ui::notice(l, severity, &wording, []));
    }
    col.into()
}

fn device_body<'a>(app: &'a App, l: Ctx) -> Element<'a, Message> {
    let p = l.pal;
    let name = app.device_name_shown();
    let shown = (app.onboarding.device.as_ref())
        .and_then(|d| app.connection.entry(d.master))
        .map(|m| m.label.clone());
    let error = app
        .onboarding
        .flow
        .attempted()
        .then(|| app.onboarding_blocked(Step::Device, None))
        .flatten();
    let input = Field::new(
        l,
        "Device name",
        "e.g. Work laptop",
        &name,
        FieldState::Editable(Box::new(|s| onb(OnbMsg::DeviceName(s)))),
    )
    .quiet();
    let intro = match shown {
        Some(label) => format!("This device is now connected to {}.", master_place(&label)),
        None => String::from("This device is now connected."),
    };
    column![
        l.label(intro, 13.0, p.muted),
        field(
            l,
            "Device name",
            Some("Shown in the master's list of devices. You can rename it later in Masters."),
            error,
            input,
        ),
    ]
    .spacing(Spacing::Lg.pixels())
    .into()
}

fn handoff_body<'a>(app: &'a App, l: Ctx, step: Step, hold: Option<Hold>) -> Element<'a, Message> {
    let p = l.pal;
    let facts = app.onboarding_facts();
    let master = facts.primary.as_ref();
    let label = master.map_or("the master", |m| m.label.as_str());
    let (what, why) = match step {
        Step::Model => (
            "Add a model",
            "hn-code needs a model profile: the AI provider to use and your key for it. The key stays on the master.",
        ),
        Step::Project => (
            "Add a project",
            "A project is a Git repository on the master's computer. Sessions work inside it.",
        ),
        _ => (
            "Start a session",
            "A session is one conversation with a model, inside a project.",
        ),
    };
    let mut col = column![
        l.label(what, 16.0, p.text).font(SEMIBOLD),
        l.label(why, 13.0, p.muted),
    ]
    .spacing(Spacing::Md.pixels());
    let status = match hold {
        Some(Hold::Offline) => Some(format!("Waiting for {} to connect…", master_place(label))),
        Some(Hold::Loading) => Some(format!("Reading from {}…", master_place(label))),
        Some(Hold::Failed) => Some(format!("Could not read from {}.", master_place(label))),
        None => None,
    };
    if let Some(status) = status {
        col = col.push(l.label(status, 13.0, p.amber));
    }
    if let (Some(master), Some(hold)) = (master, hold) {
        let id = master.id;
        let again = match hold {
            Hold::Failed => Some(outline(l, "Try again", onb(OnbMsg::Retry(id)))),
            Hold::Offline => app
                .connection
                .entry(id)
                .filter(|m| m.can_connect())
                .map(|_| outline(l, "Connect now", Message::Connection(ConnMsg::Connect(id)))),
            Hold::Loading => None,
        };
        if let Some(button) = again {
            col = col.push(row![button, Space::new().width(Fill)]);
        }
        if let Some(hint) = app.connection.entry(id).and_then(|m| m.hint()) {
            col = col.push(l.label(hint, 12.0, p.amber));
        }
    }
    crate::ui::scroll(l, col)
}

/// A checklist mark for `status`.
pub(super) const fn mark(status: Status) -> &'static str {
    match status {
        Status::Done => "✓",
        Status::Todo => "○",
        Status::Unknown => "…",
    }
}
