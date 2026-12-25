//! The card in place of the message field: both answers side by side, none preselected.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::{ChoiceAnswer, ChoiceCard, ChoiceStep, Wording};
use client_state::re_exports::SessionId;
use client_state::view::{Actor, ChoiceEnd, Q, SummaryWriter};
use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{App, Message};
use crate::icons::{Icon, icon};
use crate::theme::{self, IconSize, Radius, Type};
use crate::ui::{Action, ActionKind, ActionState, Ctx, SEMIBOLD, SizeClass, Spacing, para};

use super::ChoiceMsg;

/// `card` of the open `session`, whose content scrolls beyond `cap`.
pub(crate) fn card<'a>(
    app: &App,
    l: Ctx,
    session: Q<SessionId>,
    card: &ChoiceCard,
    cap: f32,
) -> Element<'a, Message> {
    let p = l.pal;
    let head = row![
        icon(Icon::Fold, l.icon_size(IconSize::Lg), p.accent),
        para(l, card.title(), Type::Heading, p.text)
            .font(SEMIBOLD)
            .width(Fill),
    ]
    .spacing(l.space(Spacing::Md))
    .align_y(Center);
    let ended = matches!(card.step, ChoiceStep::Ended(_));
    let size = card.size().filter(|_| !ended);
    let size = size.map(|size| para(l, size, Type::Body, p.text));
    let content = column![
        head,
        size,
        answers(app, l, session, card),
        state(app, l, session, card),
        problem(l, card),
        foot(app, l, session, card),
    ]
    .spacing(l.space(Spacing::Md))
    .width(Fill);
    let content = crate::ui::Scroll::new(l, content).gutter().max_height(cap);
    let card = container(content)
        .padding(l.space(match l.size {
            SizeClass::Compact => Spacing::Md,
            SizeClass::Medium | SizeClass::Wide => Spacing::Lg,
        }))
        .width(Fill)
        .style(theme::outlined(
            p,
            p.surface,
            p.accent,
            l.radius(Radius::Xl),
        ));
    card.into()
}

/// The question and both answers, side by side where there is room.
fn answers<'a>(
    app: &App,
    l: Ctx,
    session: Q<SessionId>,
    card: &ChoiceCard,
) -> Option<Element<'a, Message>> {
    if card.answers().is_empty() {
        return None;
    }
    let sides = card
        .answers()
        .iter()
        .map(|answer| side(app, l, session, card, answer));
    let sides: Element<'a, Message> = match l.size {
        SizeClass::Compact => column(sides).spacing(l.space(Spacing::Lg)).into(),
        SizeClass::Medium | SizeClass::Wide => row(sides).spacing(l.space(Spacing::Lg)).into(),
    };
    let ask = para(l, client_present::choice_ask(), Type::Body, l.pal.text).font(SEMIBOLD);
    Some(
        column![ask, sides]
            .spacing(l.space(Spacing::Md))
            .width(Fill)
            .into(),
    )
}

fn side<'a>(
    app: &App,
    l: Ctx,
    session: Q<SessionId>,
    card: &ChoiceCard,
    answer: &ChoiceAnswer,
) -> Element<'a, Message> {
    let press = if app.sink.is_none() {
        offline()
    } else if answer.usable {
        let choice = ChoiceMsg::Answer(session, card.id, answer.writer);
        ActionState::Enabled(Message::Choice(choice))
    } else {
        ActionState::Disabled(Wording {
            headline: answer.lines.join(" ").into(),
            detail: None,
            next: None,
        })
    };
    // Both alike, so that none looks like the one to take.
    let button = Action::new(answer.label.clone(), ActionKind::Secondary, press)
        .id(answer_id(answer.writer))
        .width(Fill)
        .view(l);
    let color = if answer.usable {
        l.pal.muted
    } else {
        l.pal.text
    };
    let lines = answer.lines.iter().cloned();
    let lines = lines.map(|line| para(l, line, Type::Small, color).into());
    column![button, column(lines).spacing(l.space(Spacing::Xxs))]
        .spacing(l.space(Spacing::Sm))
        .width(Fill)
        .into()
}

/// Nothing can be sent, for example in the demo.
fn offline() -> ActionState {
    ActionState::Disabled(Wording {
        headline: "Connect hn-code to answer".into(),
        detail: None,
        next: None,
    })
}

/// Names an answer button.
pub(crate) const fn answer_id(writer: SummaryWriter) -> &'static str {
    match writer {
        SummaryWriter::Old => "choice-old",
        SummaryWriter::New | SummaryWriter::Unknown(_) => "choice-new",
    }
}

/// Where it stands while there is nothing to choose from.
fn state<'a>(
    app: &App,
    l: Ctx,
    session: Q<SessionId>,
    card: &ChoiceCard,
) -> Option<Element<'a, Message>> {
    let by: Option<Actor> = match card.step {
        ChoiceStep::Ended(ChoiceEnd::Answered { by, .. }) => Some(by),
        _ => None,
    };
    let other = crate::plans::other_device(&app.model, session.master(), by);
    let text = card.state(other.as_deref())?;
    Some(para(l, text, Type::Body, l.pal.muted).into())
}

/// Why this window's last answer or removal did not work.
fn problem<'a>(l: Ctx, card: &ChoiceCard) -> Option<Element<'a, Message>> {
    let problem = card.problem.clone()?;
    let detail = problem.detail.map(String::from);
    let text = crate::errors::sentences([problem.headline.into_owned()].into_iter().chain(detail));
    let mark = icon(Icon::Alert, l.icon_size(IconSize::Sm), l.pal.amber);
    Some(
        row![mark, para(l, text, Type::Body, l.pal.text).width(Fill)]
            .spacing(l.space(Spacing::Sm))
            .align_y(Center)
            .into(),
    )
}

/// What happens to the request, and the ways out other than an answer.
fn foot<'a>(
    app: &App,
    l: Ctx,
    session: Q<SessionId>,
    card: &ChoiceCard,
) -> Option<Element<'a, Message>> {
    let item = card.question.as_ref().map(|question| question.item);
    let item = item.filter(|_| card.removable());
    let press = |message| match app.sink {
        None => offline(),
        Some(_) => ActionState::Enabled(Message::Choice(message)),
    };
    let button = |label: &str, press| Action::new(label, ActionKind::Ghost, press).view(l);
    let reread = card
        .rereadable()
        .then(|| button(client_present::choice_reread(), press(ChoiceMsg::Reread)));
    let instead = item.zip(card.old_model_instead());
    let long = instead.is_some();
    let instead = instead.map(|(item, (profile, label))| {
        let queue = app.model.queue(session);
        // The change is made to the message as the queue has it.
        let press = match queue.and_then(|queue| queue.row(item)) {
            None if app.sink.is_some() => ActionState::Pending,
            _ => press(ChoiceMsg::UseOldModel(session, item, profile)),
        };
        button(&label, press)
    });
    let remove = item.map(|item| {
        let label = card.remove_label();
        button(label, press(ChoiceMsg::Remove(session, item)))
    });
    if reread.is_none() && remove.is_none() {
        return None;
    }
    let note = remove
        .is_some()
        .then(|| para(l, card.unsent(), Type::Small, l.pal.muted));
    let buttons = [reread, instead, remove].into_iter().flatten();
    let buttons = row(buttons).spacing(l.space(Spacing::Sm)).wrap();
    Some(match l.size {
        // Three buttons leave no room beside the sentence.
        _ if long => column![note, buttons].spacing(l.space(Spacing::Xs)).into(),
        SizeClass::Compact => column![note, buttons].spacing(l.space(Spacing::Xs)).into(),
        SizeClass::Medium | SizeClass::Wide => row![note, Space::new().width(Fill), buttons]
            .spacing(l.space(Spacing::Md))
            .align_y(Center)
            .into(),
    })
}
