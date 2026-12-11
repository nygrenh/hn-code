//! The model profile screen: the list of profiles, or the wizard on its own page.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use iced::Element;
use iced::widget::column;

use crate::app::{App, Message};
use crate::ui::{Action, ActionKind, ActionState, Ctx, Field, FieldState, Modal, ModalSize};

use super::{ProfileFeedback, ProfilesMsg};

mod list;
mod page;
mod steps;

pub(super) fn msg(m: ProfilesMsg) -> Message {
    Message::Profiles(m)
}

/// A single-line text field. Enter is the wizard's key, not the field's.
pub(super) fn input<'a>(
    l: Ctx,
    hint: &'a str,
    value: &'a str,
    on: impl Fn(String) -> ProfilesMsg + 'a,
) -> Field<'a> {
    Field::new(
        l,
        hint,
        hint,
        value,
        FieldState::Editable(Box::new(move |s| msg(on(s)))),
    )
    .quiet()
}

/// A secondary control in the profile form.
pub(super) fn small<'a>(ctx: Ctx, label: &str, on: Option<ProfilesMsg>) -> Element<'a, Message> {
    let state = match on {
        Some(message) => ActionState::Enabled(msg(message)),
        None => ActionState::Pending,
    };
    Action::new(label, ActionKind::Secondary, state).view(ctx)
}

/// The screen over a dimmed scrim.
pub(crate) fn view<'a>(
    app: &'a App,
    l: Ctx,
    state: &'a super::ProfileForm,
) -> Option<Element<'a, Message>> {
    if state.wizard {
        return Some(page::page(app, l, state));
    }
    let mut body = column![list::list(app, l)].spacing(Spacing::Sm.pixels());
    if let Some(note) = &state.note {
        let severity = match note {
            ProfileFeedback::Invalid(_) | ProfileFeedback::Unlisted => {
                crate::app::Severity::Warning
            }
            ProfileFeedback::NoChanges | ProfileFeedback::KeyReplaced(_) => {
                crate::app::Severity::Info
            }
        };
        body = body.push(crate::ui::notice(l, severity, &note.wording(), []));
    }
    let add = Action::new(
        "Add a model profile",
        ActionKind::Primary,
        ActionState::Enabled(msg(ProfilesMsg::Add)),
    );
    Some(
        Modal::new(
            l,
            "Model profiles",
            ModalSize::Large,
            body,
            [add],
            Some(msg(ProfilesMsg::Close)),
        )
        .into(),
    )
}

impl ProfileFeedback {
    pub(crate) fn wording(&self) -> client_present::Wording {
        match self {
            Self::Invalid(reason) => client_present::Wording::label(reason),
            Self::NoChanges => client_present::Wording::label("Nothing changed"),
            Self::Unlisted => client_present::Wording::label("That profile is no longer listed")
                .with_detail("Refresh the profile list"),
            Self::KeyReplaced(name) => client_present::Wording {
                headline: format!("Replaced the key of {}", client_present::profile_name(name))
                    .into(),
                detail: None,
                next: None,
            },
        }
    }
}
