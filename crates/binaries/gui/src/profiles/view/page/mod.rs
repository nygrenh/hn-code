//! The wizard page: its frame, the submission and the done screen.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::ui::Spacing;

use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::ui::Ctx;
use crate::wizard::{Chrome, Nav, Submission, Surface, done_screen, frame, outline};

use super::super::{Field, ProfileForm, ProfilesMsg, Step};
use super::{msg, steps};

fn nav(nav: Nav) -> Message {
    msg(ProfilesMsg::Nav(nav))
}

/// The message about `field`, once it is worth showing: the user pressed the
/// primary button, or typed something that cannot be right.
pub(super) fn shown(app: &App, form: &ProfileForm, step: Step, field: Field) -> Option<String> {
    let live = match field {
        Field::BaseUrl | Field::Limits | Field::Reasoning | Field::Routing => true,
        Field::Name => !form.name.trim().is_empty(),
        _ => false,
    };
    if !live && !form.flow.attempted() {
        return None;
    }
    app.profile_issue(form, step, field)
}

pub(super) fn page<'a>(app: &'a App, l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    if matches!(form.flow.submission, Submission::Done) {
        return crate::ui::Modal::new(
            l,
            "Model profiles",
            crate::ui::ModalSize::Medium,
            done(app, l, form),
            [],
            None,
        )
        .into();
    }
    let step = form.current_step();
    let primary = if step != Step::Review {
        "Next"
    } else if form.fresh {
        "Create profile"
    } else {
        "Save changes"
    };
    let title = if form.fresh {
        "Add a model profile"
    } else {
        "Edit model profile"
    };
    let chrome = Chrome {
        title,
        flow: &form.flow,
        body: steps::body(app, l, form, step),
        primary,
        blocked: app.profile_blocked(form),
        cancel: Some("Cancel"),
        back: true,
        wrap: nav,
    };
    frame(l, chrome, Surface::Overlay)
}

fn done<'a>(app: &'a App, l: Ctx, form: &'a ProfileForm) -> Element<'a, Message> {
    let name = form
        .editing
        .as_ref()
        .map_or_else(|| form.name.clone(), |e| e.original.name.clone());
    let master = app.profile_master_label(form.target(&app.model));
    if !form.fresh {
        let done = done_screen(
            l,
            format!("Saved {name}"),
            format!("The changes are stored on {master}."),
            "Close",
            nav(Nav::Primary),
        );
        return done;
    }
    if app.profile_returns() {
        let detail = format!("{name} is stored on {master}. It is selected in your wizard.");
        return done_screen(
            l,
            format!("{name} is ready"),
            detail,
            "Back to the wizard",
            nav(Nav::Primary),
        );
    }
    let detail = format!(
        "{name} is stored on {master}. Next, point hn-code at a project so you can start a conversation."
    );
    let main = done_screen(
        l,
        format!("{name} is ready"),
        detail,
        "Use it in a project",
        nav(Nav::Primary),
    );
    column![
        container(main).height(Fill),
        row![Space::new().width(Fill), outline(l, "Close", nav(Nav::Esc)),].align_y(Center),
    ]
    .spacing(Spacing::Md.pixels())
    .height(Fill)
    .into()
}
