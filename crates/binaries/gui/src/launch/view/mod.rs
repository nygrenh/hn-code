//! What a running launch shows: its step, or what failed and the way to retry.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::{Case, LaunchStep};
use iced::Element;

use crate::app::{Message, Severity};
use crate::theme::Type;
use crate::ui::{Action, ActionKind, ActionState, Ctx, Problem, para};

use super::Launch;

pub(crate) fn status<'a>(ctx: Ctx, launch: &Launch, retry: Message) -> Element<'a, Message> {
    let step = launch.step().unwrap_or(LaunchStep::Session);
    let Some(failure) = &launch.failure else {
        return para(
            ctx,
            format!(
                "{}…",
                client_present::launch_progress(step).headline(Case::Sentence)
            ),
            Type::Small,
            ctx.pal.muted,
        )
        .into();
    };
    let cause = client_present::failure(failure, None);
    let mut text = cause.headline.into_owned();
    if let Some(detail) = cause.detail {
        text = format!("{text}. {detail}");
    }
    Problem::new(
        Severity::Error,
        client_present::launch_failed(step).headline(Case::Sentence),
    )
    .body(text)
    .actions([Action::new(
        "Try again",
        ActionKind::Secondary,
        ActionState::Enabled(retry),
    )])
    .view(ctx)
}
