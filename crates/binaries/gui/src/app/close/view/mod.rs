//! Unsaved work and failed close-operation consent.
use crate::prelude::*;

use crate::theme::Type;

use iced::Element;

use crate::ui::{Action, ActionKind, ActionState, Ctx, Modal, ModalSize, Spacing};

use super::super::Message;
use super::Prompt;

pub(crate) fn view(
    prompt: Prompt,
    shutdown_failed: bool,
    save_failed: bool,
    l: Ctx,
) -> Element<'static, Message> {
    if prompt.producer_wait {
        return Modal::new(
            l,
            "An operation is still running",
            ModalSize::Small,
            crate::ui::para(
                l,
                "Keep the window open until the connection finishes, then try closing again.",
                Type::Small,
                l.pal.muted,
            ),
            [Action::new(
                "Keep open",
                ActionKind::Secondary,
                ActionState::Enabled(Message::CloseConsent {
                    window: prompt.window,
                    attempt: prompt.attempt,
                    consent: prompt.consent,
                    proceed: false,
                }),
            )],
            None,
        )
        .into();
    }
    let detail = match prompt.counts {
        _ if shutdown_failed => {
            "The client did not stop cleanly. Keep the window open or close anyway.".to_owned()
        }
        Some(counts) if save_failed && counts.unsafe_rows() > 0 => format!(
            "The window state could not be saved locally. {} unconfirmed changes are also not known to be saved ({} memory only, {} waiting to save, {} unavailable, {} failed). Close anyway or keep the window open.",
            counts.unsafe_rows(), counts.memory_only, counts.awaiting_write, counts.unavailable, counts.failed
        ),
        Some(counts) if prompt.failed && counts.unsafe_rows() > 0 => format!(
            "The close check could not finish. The last snapshot showed {} unconfirmed changes not known to be saved ({} memory only, {} waiting to save, {} unavailable, {} failed). Newer changes may not be included.",
            counts.unsafe_rows(), counts.memory_only, counts.awaiting_write, counts.unavailable, counts.failed
        ),
        Some(counts) if counts.unsafe_rows() > 0 => format!(
            "{} unconfirmed changes are not known to be saved ({} memory only, {} waiting to save, {} unavailable, {} failed).",
            counts.unsafe_rows(), counts.memory_only, counts.awaiting_write, counts.unavailable, counts.failed
        ),
        None if save_failed => "The window state could not be saved locally. Keep the window open or close anyway.".to_owned(),
        Some(_) if save_failed => "The window state could not be saved locally. Keep the window open or close anyway.".to_owned(),
        Some(_) if prompt.failed => "The latest changes could not be verified. Keep the window open or close with your changes at risk.".to_owned(),
        Some(_) => "The current snapshot showed no unconfirmed outbox items.".to_owned(),
        None if prompt.failed => "The latest changes could not be verified. Keep the window open or close with your changes at risk.".to_owned(),
        None => "The current changes could not be verified. Keep the window open or close with your changes at risk.".to_owned(),
    };
    let mut details = iced::widget::column![];
    if prompt.dirty_layers > 0 {
        let forms = if prompt.dirty_layers == 1 {
            "form"
        } else {
            "forms"
        };
        details = details.push(crate::ui::para(
            l,
            format!(
                "Closing will discard edits in {} open {forms}.",
                prompt.dirty_layers
            ),
            Type::Body,
            l.pal.text,
        ));
    }
    if prompt.dirty_layers == 0
        || prompt.failed
        || save_failed
        || shutdown_failed
        || prompt.counts.is_some_and(|counts| counts.unsafe_rows() > 0)
    {
        details = details.push(crate::ui::para(l, detail, Type::Small, l.pal.muted));
    }
    Modal::new(
        l,
        "Close hn-code?",
        ModalSize::Small,
        details.spacing(l.space(Spacing::Sm)),
        [
            Action::new(
                "Keep open",
                ActionKind::Secondary,
                ActionState::Enabled(Message::CloseConsent {
                    window: prompt.window,
                    attempt: prompt.attempt,
                    consent: prompt.consent,
                    proceed: false,
                }),
            ),
            Action::new(
                "Close anyway",
                ActionKind::Danger,
                ActionState::Enabled(Message::CloseConsent {
                    window: prompt.window,
                    attempt: prompt.attempt,
                    consent: prompt.consent,
                    proceed: true,
                }),
            ),
        ],
        None,
    )
    .into()
}
