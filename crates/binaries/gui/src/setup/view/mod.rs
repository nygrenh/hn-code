//! The Setup screen: a model, a project, and one button.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::{Case, LaunchStep, StartBlock, Wording};
use iced::widget::{column, container, row};
use iced::{Center, Element, Fill, Length};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme::{self, Extent, IconSize, Radius, Type};
use crate::ui::{
    Action, ActionKind, ActionState, Callout, Ctx, Problem, Scroll, Spacing, Tone, para, section,
};

use super::{Setup, SetupMsg};

mod model;
mod project;
mod service;

/// What the screen shows beyond Setup's own state.
pub(crate) struct Props<'a> {
    pub(crate) setup: &'a Setup,
    pub(crate) stage: Stage<'a>,
    /// Whether the master runs on this computer.
    pub(crate) here: bool,
    /// Whether commands run without asking, which the screen must say.
    pub(crate) commands_unasked: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Stage<'a> {
    /// No master answers yet; the label names the one being reached.
    /// The label and whether a start or pairing is under way.
    Waiting(Option<&'a str>, bool),
    Ready {
        block: Option<StartBlock>,
    },
}

fn msg(message: SetupMsg) -> Message {
    Message::Setup(message)
}

pub(super) fn card<'a>(ctx: Ctx, body: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(body)
        .padding(ctx.space(Spacing::Md))
        .width(Fill)
        .style(theme::card(ctx.pal, ctx.radius(Radius::Lg)))
        .into()
}

fn head<'a>(ctx: Ctx) -> Element<'a, Message> {
    let title = client_present::setup_title();
    let tile = container(icon(
        Icon::Sparkles,
        ctx.icon_size(IconSize::Lg),
        ctx.pal.accent,
    ))
    .padding(ctx.space(Spacing::Md))
    .style(theme::card(ctx.pal, ctx.radius(Radius::Lg)));
    let mut col = column![
        tile,
        para(
            ctx,
            title.headline.clone().into_owned(),
            Type::Title,
            ctx.pal.text
        )
    ]
    .spacing(ctx.space(Spacing::Lg));
    if let Some(detail) = title.detail {
        col = col.push(para(ctx, detail.into_owned(), Type::Body, ctx.pal.muted));
    }
    col.into()
}

fn waiting<'a>(ctx: Ctx, label: Option<&str>, busy: bool) -> Element<'a, Message> {
    let wording = client_present::setup_waiting(label, busy);
    let mut body = column![para(
        ctx,
        wording.headline.into_owned(),
        Type::Prose,
        ctx.pal.text
    )]
    .spacing(ctx.space(Spacing::Xs));
    if let Some(detail) = wording.detail {
        body = body.push(para(ctx, detail.into_owned(), Type::Small, ctx.pal.muted));
    }
    if label.is_some() || busy {
        return card(ctx, body);
    }
    let actions = row![
        Action::new(
            "Set up on this computer",
            ActionKind::Primary,
            ActionState::Enabled(msg(SetupMsg::Connect(
                crate::connection::ConnectMode::Local
            ))),
        )
        .view(ctx),
        Action::new(
            "Use another computer",
            ActionKind::Ghost,
            ActionState::Enabled(msg(SetupMsg::Connect(
                crate::connection::ConnectMode::Remote
            ))),
        )
        .view(ctx),
    ]
    .spacing(ctx.space(Spacing::Sm));
    card(ctx, body.push(actions).spacing(ctx.space(Spacing::Md)))
}

/// The unasked-commands warning, when it applies.
fn warning<'a>(ctx: Ctx, props: &Props<'a>) -> Option<Element<'a, Message>> {
    if !props.commands_unasked {
        return None;
    }
    let warning = client_present::commands_not_sandboxed();
    Some(
        Callout::new(Tone::Warning, warning.headline.into_owned())
            .body(
                warning
                    .detail
                    .map(std::borrow::Cow::into_owned)
                    .unwrap_or_default(),
            )
            .icon(Icon::Shield)
            .actions([Action::new(
                client_present::change_defaults().headline(Case::Sentence),
                ActionKind::Ghost,
                ActionState::Enabled(msg(SetupMsg::Defaults)),
            )])
            .view(ctx),
    )
}

/// The start button with its launch status and, when blocked, the reason.
fn footer<'a>(ctx: Ctx, props: &Props<'a>) -> Element<'a, Message> {
    let mut col = column![].spacing(ctx.space(Spacing::Sm));
    let block = match props.stage {
        Stage::Ready { block } => block,
        Stage::Waiting(..) => return col.into(),
    };
    if let Some(launch) = &props.setup.launch {
        col = col.push(crate::launch::status(ctx, launch, msg(SetupMsg::Retry)));
    }
    let state = match block {
        None => ActionState::Enabled(msg(SetupMsg::Start)),
        Some(StartBlock::Working) => ActionState::Pending,
        Some(reason) => ActionState::Disabled(client_present::start_blocked(reason)),
    };
    col = col.push(
        Action::new(
            client_present::start_coding().headline(Case::Sentence),
            ActionKind::Primary,
            state,
        )
        .width(Length::Fill)
        .view(ctx),
    );
    if let Some(
        reason @ (StartBlock::NoMaster
        | StartBlock::NoModel
        | StartBlock::NoKey
        | StartBlock::NoModelId
        | StartBlock::NoProject),
    ) = block
    {
        col = col.push(para(
            ctx,
            client_present::start_blocked(reason).headline(Case::Sentence),
            Type::Small,
            ctx.pal.muted,
        ));
    }
    col.into()
}

/// The scrolling part of the screen.
fn content<'a>(ctx: Ctx, props: &Props<'a>) -> Element<'a, Message> {
    let mut page = column![head(ctx)].spacing(ctx.space(Spacing::Xl));
    match &props.stage {
        Stage::Waiting(label, busy) => page = page.push(waiting(ctx, *label, *busy)),
        Stage::Ready { .. } => {
            page = page
                .push(section(
                    ctx,
                    &client_present::model_heading().headline(Case::Sentence),
                    model::view(ctx, props),
                ))
                .push(section(
                    ctx,
                    &client_present::project_heading().headline(Case::Sentence),
                    project::view(ctx, props.setup),
                ));
            if let Some(warning) = warning(ctx, props) {
                page = page.push(warning);
            }
        }
    }
    page.max_width(ctx.extent(Extent::Column))
        .width(Fill)
        .into()
}

/// The screen's content, without the page around it.
pub(crate) fn body<'a>(ctx: Ctx, props: &Props<'a>) -> Element<'a, Message> {
    column![content(ctx, props), footer(ctx, props)]
        .spacing(ctx.space(Spacing::Xl))
        .max_width(ctx.extent(Extent::Column))
        .width(Fill)
        .into()
}

/// The whole screen; the start button stays below the scrolling content.
pub(crate) fn view<'a>(ctx: Ctx, props: &Props<'a>) -> Element<'a, Message> {
    let pad = ctx.space(Spacing::Xxl);
    let scrolling = Scroll::new(
        ctx,
        container(content(ctx, props)).center_x(Fill).padding(pad),
    )
    .height(Fill);
    let pinned = container(footer(ctx, props))
        .max_width(ctx.extent(Extent::Column))
        .padding([ctx.space(Spacing::Md), pad]);
    container(column![scrolling, container(pinned).center_x(Fill)])
        .width(Fill)
        .height(Fill)
        .style(theme::flat(ctx.pal.bg))
        .into()
}
