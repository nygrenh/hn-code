//! Single-page forms for profile fields and API key replacement.
use crate::prelude::*;

use crate::theme::Type;

use iced::Element;
use iced::widget::column;

use crate::app::{App, LayerId, Message, Severity};
use crate::ui::{ActionState, Ctx, ModalSize, Spacing};

use super::super::{ProfileFeedback, ProfileForm, ProfilesMsg, Step};
use super::{msg, page, steps};

pub(super) fn view<'a>(
    app: &'a App,
    l: Ctx,
    owner: LayerId,
    form: &'a ProfileForm,
) -> Element<'a, Message> {
    let editing = form.editing.as_ref();
    let mut body = column![].spacing(l.space(Spacing::Lg));
    let mut title = "Edit model profile".to_owned();
    if let Some(editing) = editing {
        let name = client_present::profile_name(&editing.original.name);
        title = format!(
            "{} {name}",
            if form.key_only {
                "Replace API key for"
            } else {
                "Edit"
            }
        );
    }
    if let Some(submission) = &form.submission {
        body = body.push(page::progress(l, submission));
    } else if form.key_only {
        body = body.push(steps::connection::stored_key(app, l, form));
    } else {
        if let Some(editing) = editing {
            let master = editing.original.id.master();
            let kind = super::super::kind::label(
                app.catalog.offers.get(&master),
                editing.original.provider.kind(),
            );
            body = body.push(l.label(kind, Type::Body, l.pal.muted));
        }
        let sections = [
            Step::Name,
            Step::Model,
            Step::Connection,
            Step::Reasoning,
            Step::Routing,
        ];
        for step in sections {
            if step != Step::Routing || form.is_openrouter() {
                let item = steps::body(app, l, form, step);
                body = body.push(item);
            }
        }
        if let Some(note @ ProfileFeedback::NoChanges) = &form.note {
            body = body.push(crate::ui::notice(l, Severity::Info, &note.wording(), []));
        }
    }
    let save = if form.submitting_request() {
        ActionState::Pending
    } else {
        ActionState::Enabled(msg(ProfilesMsg::Save(owner)))
    };
    let size = if form.key_only {
        ModalSize::Small
    } else {
        ModalSize::Large
    };
    crate::form::modal(l, owner, title, size, crate::wizard::anchored(body), save)
}
