//! Single-page device-name form.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::Wording;
use iced::Element;
use iced::widget::column;

use crate::app::{App, LayerId, Message};
use crate::form::{self, PhaseFailure, Validate};
use crate::ui::{ActionState, Ctx, Field, FieldState, ModalSize, Spacing};

use super::super::ConnMsg;
use super::{DeviceName, FIELD_ID, NameField, NameIssue, NameMsg};

pub(crate) fn view<'a>(
    app: &App,
    ctx: Ctx,
    owner: LayerId,
    form: &'a DeviceName,
) -> Element<'a, Message> {
    let save = Message::Connection(ConnMsg::DeviceName(NameMsg::Save(owner)));
    let busy = form.busy();
    let disabled = busy || form.verifying();
    let state = if disabled {
        FieldState::Disabled(Wording::label("Checking the submitted name"))
    } else {
        FieldState::Editable(Box::new(move |text| {
            Message::Connection(ConnMsg::DeviceName(NameMsg::Edit(owner, text)))
        }))
    };
    let mut field = Field::new(
        ctx,
        "Device name",
        "e.g. Work laptop",
        form.draft.values(),
        state,
    )
    .on_submit(save.clone())
    .id(FIELD_ID);
    if form.attempted
        && let Some(issue) = form.validate().first()
    {
        field = field.error(match (issue.field, issue.issue) {
            (NameField::Name, NameIssue::Blank) => "Enter a device name",
            (NameField::Name, NameIssue::TooLong) => "Enter a name of at most 64 bytes",
        });
    }
    let mut body = column![field].spacing(ctx.space(Spacing::Md));
    if let Some(submission) = &form.submission {
        body = body.push(form::progress(
            ctx,
            submission,
            |_| "Save device name".into(),
            PhaseFailure::wording,
        ));
    }
    let save = if busy {
        ActionState::Pending
    } else if app
        .connection
        .entry(form.target.master())
        .is_none_or(|entry| !entry.ready())
    {
        ActionState::Disabled(Wording::label("Connect to the master first"))
    } else {
        ActionState::Enabled(save)
    };
    let title = if form.setup {
        "Name this device"
    } else {
        "Rename device"
    };
    form::modal(ctx, owner, title, ModalSize::Small, body, save)
}
