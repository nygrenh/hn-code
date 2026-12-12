//! Actionable checklist rows and their selected-master resource context.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::Element;

use crate::app::{App, LayerId, Message};
use crate::ui::{Action, ActionKind, ActionState, Ctx, ListRow};

use super::super::facts::{Facts, Status, Step};
use super::{OnbMsg, onb};

pub(super) fn item<'a>(
    app: &App,
    facts: &Facts,
    ctx: Ctx,
    owner: LayerId,
    step: Step,
) -> Element<'a, Message> {
    let status = facts.status(step);
    let (title, count) = match step {
        Step::Master => ("Connect a master", None),
        Step::Device => ("Name this device", None),
        Step::Model => ("Add a model", facts.profiles.value),
        Step::Project => ("Add a project", facts.projects.value),
        Step::Session => ("Start a session", facts.sessions.value),
    };
    let skipped = status == Status::Todo
        && app
            .onboarding
            .skipped
            .contains(&(app.onboarding.selected, step));
    let state = match status {
        Status::Done => "Complete",
        Status::Todo if skipped => "Skipped for now",
        Status::Todo => "To do",
        Status::Offline => "Waiting for a connection",
        Status::Loading => "Waiting for current data",
        Status::Failed => "Could not read current data",
    };
    let detail = count.map_or_else(
        || state.to_owned(),
        |count| {
            if matches!(status, Status::Done | Status::Todo) {
                format!("{state} · {count} available")
            } else {
                format!("{state} · {count} last seen")
            }
        },
    );
    let label = if step == Step::Master && facts.connected {
        "Add another master"
    } else {
        "Open"
    };
    let open = if facts.can_open(step) {
        ActionState::Enabled(onb(OnbMsg::Open(owner, step)))
    } else {
        let why = if !facts.selected {
            "Connect a master first"
        } else if !facts.connected {
            "Wait for the selected master to connect"
        } else if step == Step::Session {
            "A current model and project are required"
        } else {
            "Wait for this device to appear"
        };
        ActionState::Disabled(Wording::label(why))
    };
    let mut actions = vec![Action::new(label, ActionKind::Secondary, open)];
    let retry = match status {
        Status::Failed => Some(if step == Step::Model {
            "Try again"
        } else {
            "Refresh"
        }),
        Status::Offline
            if step == Step::Master
                && app
                    .setup_master()
                    .is_some_and(|master| master.can_connect()) =>
        {
            Some("Connect now")
        }
        _ => None,
    };
    if let Some(label) = retry {
        actions.push(Action::new(
            label,
            ActionKind::Ghost,
            ActionState::Enabled(onb(OnbMsg::Retry(owner, step))),
        ));
    } else if status == Status::Todo && !skipped && step != Step::Master {
        actions.push(Action::new(
            "Skip",
            ActionKind::Ghost,
            ActionState::Enabled(onb(OnbMsg::Skip(owner, step))),
        ));
    }
    ListRow::new(ctx, title, actions).meta(detail).into()
}
