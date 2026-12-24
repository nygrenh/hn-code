//! How much of the model's space the session uses, beside the model picker.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{ContextUsage, SessionView, UsageLevel, UsageWindow};
use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill, Length};

use crate::app::{App, CommandId, Message};
use crate::theme::{Extent, Type};
use crate::ui::{Ctx, Meter, Popover, SEMIBOLD, Spacing, TipPosition, Tone, floating, para};

/// The number with its ring and, once pressed, the details above it.
pub(super) fn view<'a>(app: &'a App, l: Ctx) -> Option<Element<'a, Message>> {
    let view = app.active.and_then(|id| app.model.transcript(id))?;
    let (usage, freshness) = view.context_usage()?;
    let summary = client_present::context_usage(usage, freshness);
    let tone = match usage.level {
        _ if usage.reads_from.is_some() => Tone::Warning,
        _ if summary.mark.is_none() => Tone::Neutral,
        UsageLevel::Near | UsageLevel::Due => Tone::Warning,
        UsageLevel::Full => Tone::Danger,
        UsageLevel::Plenty | UsageLevel::Unknown(_) => Tone::Neutral,
    };
    // A dialog covers the details instead of sharing the screen with them.
    let open = app.context_open && app.layers.top().is_none();
    let title = client_present::context_title();
    let meter = Meter::new(
        &summary.figure,
        format!("{title}: {}", summary.text),
        Message::ContextDetails(!open),
    )
    .percent(summary.percent)
    .mark(summary.mark, tone)
    .old(summary.stale)
    .open(open)
    .view(l);
    let details = open.then(|| details(app, l, view, usage, summary.text));
    let meter = Popover::new(l, meter, details, Message::ContextDetails(false));
    let ask = app.command_icon(CommandId::Summarise, l, false, TipPosition::Top);
    Some(row![meter, ask].align_y(Center).into())
}

fn details<'a>(
    app: &App,
    l: Ctx,
    view: &SessionView,
    usage: &ContextUsage,
    text: String,
) -> Element<'a, Message> {
    let p = l.pal;
    let lines = client_present::context_details(usage, Some(view))
        .into_iter()
        .map(|line| {
            let color = if line.part { p.muted } else { p.text };
            let inset = line.part.then(|| Space::new().width(l.space(Spacing::Md)));
            row![
                inset,
                para(l, line.label, Type::Small, color).width(Fill),
                para(l, line.value, Type::Small, color),
            ]
            .spacing(l.space(Spacing::Sm))
            .into()
        });
    let advice =
        client_present::context_advice(usage).map(|advice| para(l, advice, Type::Small, p.text));
    let content = column![
        para(l, client_present::context_title(), Type::Body, p.text).font(SEMIBOLD),
        para(l, text, Type::Small, p.muted),
        column(lines).spacing(l.space(Spacing::Xs)),
        advice,
        crate::summaries::summarise_button(app).view(l),
        para(l, client_present::summarise_effect(), Type::Small, p.muted),
    ]
    .spacing(l.space(Spacing::Sm));
    floating(l, content)
        .padding(l.space(Spacing::Md))
        .max_width(l.extent(Extent::Popover))
        .into()
}
