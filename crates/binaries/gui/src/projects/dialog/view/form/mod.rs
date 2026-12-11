//! The register form under the project list.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use iced::Element;
use iced::widget::column;

use crate::app::{App, Message};
use crate::model::MasterRow;
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, Ctx, Field, FieldState, Line, SEMIBOLD,
};

use super::super::{Dialog, DialogFeedback, DialogMsg, MasterChoice};
use crate::projects::CatalogMsg;

fn msg(message: DialogMsg) -> Message {
    Message::Catalog(CatalogMsg::Dialog(message))
}

fn input<'a>(
    l: Ctx,
    hint: &'a str,
    value: &'a str,
    on: fn(String) -> DialogMsg,
) -> Element<'a, Message> {
    Field::new(
        l,
        hint,
        "",
        value,
        FieldState::Editable(Box::new(move |s| msg(on(s)))),
    )
    .on_submit(msg(DialogMsg::Register))
    .into()
}

pub(super) fn form<'a>(app: &'a App, l: Ctx, dialog: &'a Dialog) -> Element<'a, Message> {
    let p = l.pal;
    let mut col = column![
        l.label("REGISTER A REPOSITORY", 11.0, p.faint)
            .font(SEMIBOLD)
    ]
    .spacing(Spacing::Md.pixels());
    if app.model.masters.len() > 1 {
        let masters: Vec<MasterChoice> = app
            .model
            .masters
            .iter()
            .map(|m: &MasterRow| MasterChoice(m.id, m.label.clone()))
            .collect();
        let selected = dialog
            .master
            .and_then(|id| masters.iter().find(|m| m.0 == id).cloned());
        col = col.push(crate::ui::select(
            l,
            "Master",
            masters,
            selected.as_ref(),
            ToString::to_string,
            |m| msg(DialogMsg::Master(m)),
            client_present::Wording::label("No masters are registered"),
        ));
    }
    col = col
        .push(input(l, "Name", &dialog.name, DialogMsg::Name))
        .push(input(
            l,
            "Absolute repository path on the master",
            &dialog.path,
            DialogMsg::Path,
        ))
        .push(input(
            l,
            "Default Git branch (optional)",
            &dialog.branch,
            DialogMsg::Branch,
        ));
    let state = if dialog.registering.is_some() {
        ActionState::Pending
    } else if app.sink.is_none() {
        ActionState::Disabled(client_present::Wording::label(
            "Connect hn-code before registering a project",
        ))
    } else if dialog.mutation(&app.model).is_none() {
        ActionState::Disabled(client_present::Wording::label(
            "Enter a project name and the full repository path",
        ))
    } else {
        ActionState::Enabled(msg(DialogMsg::Register))
    };
    if let Some(note) = &dialog.note {
        let severity = match note {
            DialogFeedback::Registered(_) | DialogFeedback::Unarchived(_) => {
                crate::app::Severity::Info
            }
            DialogFeedback::MissingRegistrationFields
            | DialogFeedback::ActiveSessions(_)
            | DialogFeedback::UnarchiveFailed(_) => crate::app::Severity::Warning,
            DialogFeedback::UnexpectedReply | DialogFeedback::RegisterFailed(_) => {
                crate::app::Severity::Error
            }
        };
        col = col.push(crate::ui::notice(l, severity, &note.wording(), []));
    }
    col.push(ActionBar::new(
        l,
        Line::new(l, ""),
        [Action::new("Register", ActionKind::Primary, state)],
    ))
    .into()
}

impl DialogFeedback {
    pub(crate) fn wording(&self) -> client_present::Wording {
        use client_present::Wording;
        let headline = match self {
            Self::MissingRegistrationFields => {
                return Wording::label("Name, path and master are required");
            }
            Self::Registered(name) => format!("Registered {}", client_present::project_name(name)),
            Self::Unarchived(name) => format!("Unarchived {}", client_present::project_name(name)),
            Self::UnexpectedReply => return Wording::label("The master sent an unexpected reply"),
            Self::RegisterFailed(failure) => return client_present::failure(failure, None),
            Self::ActiveSessions(count) => crate::projects::archive_blocked(*count),
            Self::UnarchiveFailed(failure) => crate::projects::unarchive::conflict_note(failure)
                .unwrap_or_else(|| crate::errors::human_failure(failure)),
        };
        Wording {
            headline: headline.into(),
            detail: None,
            next: None,
        }
    }
}
