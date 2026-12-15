//! The folder browser dialog.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::{Case, Wording};
use client_state::view::FolderProblem;
use iced::Element;
use iced::widget::column;

use crate::app::{App, LayerId, Message};
use crate::theme::Type;
use crate::ui::{
    Action, ActionKind, ActionState, Callout, Ctx, FolderBrowser, FolderEntry, FolderListing,
    Modal, ModalSize, Spacing, Tone, para,
};

use super::{Blocked, FolderMsg, FolderPicker, Shown};

fn msg(message: FolderMsg) -> Message {
    Message::Folder(message)
}

fn listing(picker: &FolderPicker) -> FolderListing {
    if !picker.local {
        return FolderListing::Failed(client_present::folder_remote());
    }
    match &picker.shown {
        Shown::Loading => FolderListing::Loading,
        Shown::Failed(problem) => FolderListing::Failed(client_present::folder_problem(*problem)),
        Shown::Listed(listing) => FolderListing::Entries(
            listing
                .entries
                .iter()
                .map(|entry| FolderEntry {
                    name: entry.name.clone(),
                    meta: entry
                        .repo
                        .as_ref()
                        .map(|repo| client_present::folder_fact(repo.head.as_deref()))
                        .unwrap_or_default(),
                    selected: picker.selected.as_deref() == Some(entry.path.as_str()),
                    press: msg(FolderMsg::Row(entry.path.clone())),
                })
                .collect(),
        ),
    }
}

/// The dialog body and footer on their own, for the gallery.
pub(crate) fn body<'a>(ctx: Ctx, picker: &'a FolderPicker) -> Element<'a, Message> {
    let browser = FolderBrowser::new(
        picker.path.clone(),
        |text| msg(FolderMsg::Path(text)),
        listing(picker),
    )
    .up(msg(FolderMsg::Up))
    .view(ctx);
    let mut body = column![browser].spacing(ctx.space(Spacing::Md));
    if picker.selected.is_none()
        && let Some(Blocked::Problem(FolderProblem::InsideRepository)) = picker.blocked()
        && let Some(top) = picker.top().map(str::to_owned)
    {
        let wording = client_present::folder_problem(FolderProblem::InsideRepository);
        let mut note = Callout::new(Tone::Info, wording.headline.into_owned());
        if let Some(detail) = wording.detail {
            note = note.body(detail.into_owned());
        }
        let open = client_present::open_folder(&super::basename(&top)).headline(Case::Sentence);
        note = note.actions([Action::new(
            open,
            ActionKind::Secondary,
            ActionState::Enabled(msg(FolderMsg::Path(top))),
        )]);
        body = body.push(note.view(ctx));
    }
    body.into()
}

pub(crate) fn view<'a>(
    _app: &'a App,
    ctx: Ctx,
    _owner: LayerId,
    picker: &'a FolderPicker,
) -> Element<'a, Message> {
    let primary = match picker.blocked() {
        None => {
            let name = picker
                .chosen()
                .map(|picked| picked.name)
                .unwrap_or_else(|| super::basename(&picker.path));
            Action::new(
                client_present::open_folder(&name).headline(Case::Sentence),
                ActionKind::Primary,
                ActionState::Enabled(msg(FolderMsg::Confirm)),
            )
        }
        Some(blocked) => Action::new(
            "Open",
            ActionKind::Primary,
            ActionState::Disabled(match blocked {
                Blocked::Reading => Wording::label("Reading the folder"),
                Blocked::Problem(problem) => client_present::folder_problem(problem),
            }),
        ),
    };
    Modal::new(
        ctx,
        client_present::folder_picker_title().headline(Case::Sentence),
        ModalSize::Medium,
        body(ctx, picker),
        [
            Action::new(
                "Cancel",
                ActionKind::Secondary,
                ActionState::Enabled(Message::DismissLayer),
            ),
            primary,
        ],
        Some(Message::DismissLayer),
    )
    .into()
}
