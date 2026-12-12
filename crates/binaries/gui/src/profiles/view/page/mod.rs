//! Profile creation wizard and its submission progress.
use crate::prelude::*;

use iced::Element;

use crate::app::{App, Message};
use crate::ui::Ctx;
use crate::wizard::{Chrome, Nav, StepContent, frame};

use super::super::{Field, ProfileForm, ProfilesMsg, Step, ValidationIssue};
use super::{msg, steps};

fn nav(nav: Nav) -> Message {
    msg(ProfilesMsg::Nav(nav))
}

/// Displays local validation inline on edits and after an invalid wizard step.
pub(super) fn shown(app: &App, form: &ProfileForm, step: Step, field: Field) -> Option<String> {
    let live = match field {
        Field::BaseUrl | Field::Limits | Field::Reasoning | Field::Routing => true,
        Field::Name => !form.name.trim().is_empty(),
        _ => false,
    };
    if !form.editing_form() && !live && !form.flow.attempted() {
        return None;
    }
    app.profile_issue(form, step, field)
}

pub(super) fn progress<'a>(
    l: Ctx,
    submission: &crate::form::Submission<super::super::Task, super::super::SubmitIssue>,
) -> Element<'a, Message> {
    crate::form::progress(
        l,
        submission,
        |phase| phase.label().into(),
        super::super::SubmitIssue::wording,
    )
}

pub(super) fn page<'a>(app: &'a App, l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let step = form.current_step();
    let body = match &form.submission {
        Some(submission) if form.submitting_request() => {
            StepContent::Submitting(progress(l, submission))
        }
        Some(submission) => StepContent::Retry(progress(l, submission)),
        None => StepContent::Fields(steps::body(app, l, form, step)),
    };
    frame(
        l,
        Chrome {
            title: "Add a model profile",
            flow: &form.flow,
            body,
            primary: if step == Step::Review {
                "Create profile"
            } else {
                "Next"
            },
            blocked: app.profile_blocked(form),
            cancel: Some("Cancel"),
            back: true,
            wrap: nav,
        },
    )
}

pub(in crate::profiles) fn focus_invalid(issue: ValidationIssue) -> iced::Task<Message> {
    use iced::widget::operation::focus;

    match issue {
        ValidationIssue::Name | ValidationIssue::NameTooLong | ValidationIssue::NameTaken => {
            focus("profile-name")
        }
        ValidationIssue::Model => focus("profile-model"),
        ValidationIssue::BaseUrl => focus("profile-address"),
        ValidationIssue::KeyRequired | ValidationIssue::ReplacementKeyRequired => {
            focus("profile-api-key")
        }
        _ => crate::wizard::focus_first(),
    }
}
