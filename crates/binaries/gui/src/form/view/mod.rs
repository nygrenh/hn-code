//! Shared single-page modal form chrome.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use iced::Element;

use crate::app::{LayerId, Message};
use crate::ui::{Action, ActionKind, ActionState, Ctx, Modal, ModalSize};

/// Renders the editable body in a bounded scroll area above Save and Cancel.
/// The save message is scoped to the mounted form. The close button and Cancel
/// both ask the shell to apply its normal dirty-draft policy.
pub(crate) fn modal<'a>(
    ctx: Ctx,
    owner: LayerId,
    title: impl Into<String>,
    size: ModalSize,
    body: impl Into<Element<'a, Message>>,
    save: ActionState,
) -> Element<'a, Message> {
    let save = match save {
        ActionState::Enabled(message) => ActionState::Enabled(Message::FormAction {
            owner,
            action: Box::new(message),
        }),
        ActionState::Disabled(reason) => ActionState::Disabled(reason),
        ActionState::Pending => ActionState::Pending,
    };
    let cancel = Message::FormCancel(owner);
    Modal::new(
        ctx,
        title,
        size,
        body,
        [
            Action::new(
                "Cancel",
                ActionKind::Secondary,
                ActionState::Enabled(cancel.clone()),
            ),
            Action::new("Save", ActionKind::Primary, save),
        ],
        Some(cancel),
    )
    .into()
}

/// Renders the ordered phase plan, including work acknowledged before a later
/// phase failed. Owners supply safe labels and typed failure wording.
pub(crate) fn progress<'a, P, F>(
    ctx: Ctx,
    submission: &super::Submission<P, F>,
    label: impl Fn(&P) -> String,
    cause: impl Fn(&F) -> client_present::Wording,
) -> Element<'a, Message> {
    use iced::widget::column;

    use crate::ui::{Line, Spacing, para};

    use super::{Failure, PhaseState, Purpose};

    let palette = ctx.pal;
    let mut phases = column![].spacing(ctx.space(Spacing::Md));
    for (phase, state) in submission.phases() {
        let (status, color, failure) = match state {
            PhaseState::Pending => ("Waiting", palette.muted, None),
            PhaseState::Preparing(Purpose::Mutate)
            | PhaseState::Waiting {
                purpose: Purpose::Mutate,
                ..
            } => ("Working", palette.amber, None),
            PhaseState::Preparing(Purpose::Verify)
            | PhaseState::Waiting {
                purpose: Purpose::Verify,
                ..
            } => ("Checking", palette.amber, None),
            PhaseState::Uncertain { .. } => ("Waiting for confirmation", palette.amber, None),
            PhaseState::Failed(Failure::Retry(issue)) => {
                ("Needs attention", palette.red, Some(issue))
            }
            PhaseState::Failed(Failure::Verify(issue)) => {
                ("Needs verification", palette.amber, Some(issue))
            }
            PhaseState::Committed => ("Done", palette.green, None),
        };
        let mut item = column![
            Line::new(ctx, label(phase)),
            para(ctx, status, Type::Small, color),
        ]
        .spacing(ctx.space(Spacing::Xxs));
        if let Some(issue) = failure {
            let wording = cause(issue);
            item = item.push(para(ctx, wording.headline.into_owned(), Type::Small, color));
            if let Some(detail) = wording.detail {
                item = item.push(para(ctx, detail.into_owned(), Type::Small, palette.muted));
            }
        }
        phases = phases.push(item);
    }
    phases.into()
}
