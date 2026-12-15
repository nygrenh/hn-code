//! Profile creation wizard and its submission progress.
use crate::prelude::*;

use crate::theme::Type;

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

pub(super) fn page<'a>(
    app: &'a App,
    l: Ctx,
    owner: crate::app::LayerId,
    form: &'a ProfileForm,
) -> Element<'a, Message> {
    let step = form.current_step();
    let body = if let Some(profile) = &form.local_saved_profile {
        StepContent::Fields(local_saved(app, l, owner, form, profile))
    } else {
        match &form.submission {
            Some(submission) if form.submitting_request() => {
                StepContent::Submitting(progress(l, submission))
            }
            Some(submission) => StepContent::Retry(progress(l, submission)),
            None => StepContent::Fields(steps::body(app, l, form, step)),
        }
    };
    frame(
        l,
        Chrome {
            title: if form.local_saved_profile.is_some() {
                "Check local model server"
            } else {
                "Add a model profile"
            },
            flow: &form.flow,
            body,
            primary: if form.local_saved_profile.is_some() {
                "Use in a session"
            } else if form.key_only {
                "Save key"
            } else if step == Step::Review {
                "Create profile"
            } else {
                "Next"
            },
            blocked: if form.local_saved_profile.is_some() {
                (!app.saved_local_model_verified(form))
                    .then(|| "Verify the saved model before continuing".to_owned())
            } else {
                app.profile_blocked(form)
            },
            cancel: Some("Cancel"),
            back: form.local_saved_profile.is_none(),
            wrap: nav,
        },
    )
}

fn local_saved<'a>(
    app: &App,
    l: Ctx,
    owner: crate::app::LayerId,
    form: &'a ProfileForm,
    profile: &client_state::view::ProfileView,
) -> Element<'a, Message> {
    let p = l.pal;
    let mut items = vec![steps::intro(
        l,
        "The profile is saved. Verify that the selected model is available before starting a session.",
    )];
    let retry = || {
        super::small(
            l,
            "Retry check",
            Some(ProfilesMsg::CheckModels(
                owner,
                profile.id.master(),
                *profile.id.id(),
            )),
        )
    };
    if let Some(check) = app.current_saved_local_check(form) {
        if check.asked.is_some() {
            items.push(
                l.label("Checking saved profile…", Type::Small, p.muted)
                    .into(),
            );
        } else if check.failed {
            items.push(
                l.label(
                    "The saved profile could not be checked. Retry the check before continuing.",
                    Type::Small,
                    p.amber,
                )
                .into(),
            );
            items.push(retry());
        } else if let Some(result) = &check.result {
            use client_state::view::LocalModelListStatus;
            if result.status == LocalModelListStatus::Listed {
                let available = result.models.iter().any(|model| model.id == profile.model);
                items.push(
                    l.label(
                        if available {
                            "The selected model is available through the saved profile."
                        } else {
                            "The selected model was not listed by the saved profile."
                        },
                        Type::Small,
                        if available { p.green } else { p.amber },
                    )
                    .into(),
                );
                if !available {
                    items.push(retry());
                    for suggested in &result.models {
                        items.push(super::small(
                            l,
                            &format!("Use {}", suggested.id),
                            Some(crate::profiles::ProfilesMsg::UseSavedSuggestion(
                                suggested.id.clone(),
                            )),
                        ));
                    }
                }
            } else {
                items.push(
                    l.label(
                        client_present::local_model_list_status(result.status)
                            .headline(client_present::Case::Sentence),
                        Type::Small,
                        p.amber,
                    )
                    .into(),
                );
                if result.status == LocalModelListStatus::AuthenticationFailed {
                    items.push(super::small(
                        l,
                        "Replace key",
                        Some(crate::profiles::ProfilesMsg::ReplaceSavedKey),
                    ));
                }
                items.push(retry());
            }
        }
    } else {
        items.push(
            l.label("The current profile needs a check.", Type::Small, p.amber)
                .into(),
        );
        items.push(retry());
    }
    steps::stack(l, items)
}

pub(in crate::profiles) fn focus_invalid(issue: ValidationIssue) -> iced::Task<Message> {
    use iced::widget::operation::focus;

    match issue {
        ValidationIssue::Name | ValidationIssue::NameTooLong | ValidationIssue::NameTaken => {
            focus("profile-name")
        }
        ValidationIssue::Model => focus("profile-model"),
        ValidationIssue::BaseUrl | ValidationIssue::LocalAddress => focus("profile-address"),
        ValidationIssue::KeyRequired | ValidationIssue::ReplacementKeyRequired => {
            focus("profile-api-key")
        }
        _ => crate::wizard::focus_first(),
    }
}
