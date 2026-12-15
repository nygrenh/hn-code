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
    let unsaved = |counts: client_runtime::OutboxWriteCounts| client_present::Unsaved {
        memory_only: counts.memory_only as u64,
        awaiting_write: counts.awaiting_write as u64,
        unavailable: counts.unavailable as u64,
        failed: counts.failed as u64,
    };
    let at_risk = "Keep the window open or close with your changes at risk.";
    let detail = match prompt.counts {
        _ if shutdown_failed => {
            "The client did not stop cleanly. Keep the window open or close anyway.".to_owned()
        }
        Some(counts) if counts.unsafe_rows() > 0 => {
            let lead = if save_failed {
                client_present::CloseLead::SaveFailed
            } else if prompt.failed {
                client_present::CloseLead::CheckFailed
            } else {
                client_present::CloseLead::Plain
            };
            client_present::unsaved_changes(unsaved(counts), lead)
        }
        _ if save_failed => {
            "The window layout could not be saved. Keep the window open or close anyway.".to_owned()
        }
        Some(_) if !prompt.failed => "Nothing will be lost.".to_owned(),
        _ => format!("The check for unsaved changes could not finish. {at_risk}"),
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
