//! The card lane: wording and one follow-up per card.
use crate::prelude::*;

use client_present::NextStep;
use client_state::view::Target;
use iced::Element;

use crate::app::{App, Message};
use crate::connection::ConnMsg;
use crate::ui::{Action, ActionKind, ActionState, Ctx, dismiss_action, toast};

use super::FeedbackMsg;
use super::event::Event;
use super::feed::{Card, MAX_CARDS, MAX_VISIBLE};

/// The lane of cards, or `None` when there are none.
pub(in crate::app) fn lane(app: &App, ctx: Ctx) -> Option<Element<'_, Message>> {
    let feedback = &app.feedback;
    let limit = if feedback.expanded {
        MAX_CARDS
    } else {
        MAX_VISIBLE
    };
    let shown = feedback.feed.visible(limit);
    let hidden = feedback.feed.len().saturating_sub(shown.len());
    let chip = if hidden > 0 {
        Some(format!("+{hidden} more"))
    } else if feedback.expanded && feedback.feed.len() > MAX_VISIBLE {
        Some("Show fewer".to_owned())
    } else {
        None
    }
    .map(|label| {
        Action::new(
            label,
            ActionKind::Secondary,
            ActionState::Enabled(Message::Feedback(FeedbackMsg::Expand)),
        )
        .view(ctx)
    });
    let cards = shown.into_iter().map(|card| card_view(app, ctx, card));
    crate::ui::toaster(ctx, cards, chip)
}

fn card_view<'a>(app: &'a App, ctx: Ctx, card: &Card) -> Element<'a, Message> {
    let mut wording = card.event.wording(&app.model);
    wording.headline = card.counted(wording.headline.into_owned()).into();
    if card.event.stamped() {
        let mut details: Vec<String> = wording
            .detail
            .take()
            .map(|text| text.into_owned())
            .into_iter()
            .collect();
        let context = [
            card.event
                .master()
                .map(|master| crate::labels::master_label(&app.model, master)),
            card.at.map(|at| ctx.clock.when(at)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        if !context.is_empty() {
            details.push(context);
        }
        if !details.is_empty() {
            wording.detail = Some(details.join("\n").into());
        }
    }
    let follow_up = follow_up(card, wording.next).map(|(label, message)| {
        Action::new(label, ActionKind::Secondary, ActionState::Enabled(message))
    });
    let actions = follow_up
        .into_iter()
        .chain([dismiss_action(Message::Feedback(FeedbackMsg::Dismiss(
            card.id(),
        )))]);
    crate::app::layers::item_gate(
        toast(ctx, card.severity, &wording, actions),
        format!("card:{:?}", card.id()),
    )
}

/// The one follow-up button of a card, from what its event needs.
fn follow_up(card: &Card, next: Option<NextStep>) -> Option<(&'static str, Message)> {
    let act = || Message::Feedback(FeedbackMsg::Act(card.id()));
    match &card.event {
        Event::Attention(_) => return Some(("Open", act())),
        Event::Undo(offer) => return Some(("Undo", Message::Undo(offer.token))),
        _ => {}
    }
    let master = card.event.master();
    let target = match &card.event {
        Event::Request(request) => request.target,
        _ => None,
    };
    let retryable = matches!(&card.event, Event::Local(local) if local.retry.is_some());
    match next? {
        NextStep::Reconnect { master: named } => Some((
            "Reconnect",
            Message::Connection(ConnMsg::Connect(named.or(master)?)),
        )),
        NextStep::Pair => Some(("Open Masters", Message::Connection(ConnMsg::AddOpen))),
        NextStep::ReplaceKey { profile } => Some((
            "Replace key",
            Message::ReplaceProfileKey(client_state::view::Q::new(master?, profile?)),
        )),
        NextStep::ChooseModel | NextStep::ChooseProfile | NextStep::ReviewProfile => Some((
            "Model profiles",
            Message::Profiles(crate::profiles::ProfilesMsg::Open),
        )),
        NextStep::NewSession => Some((
            "New session",
            Message::NewSession(crate::new_session::NewSessionMsg::Open),
        )),
        NextStep::Refresh if matches!(target, Some(Target::Session(_))) => {
            let Some(Target::Session(session)) = target else {
                return None;
            };
            Some(("Open session", Message::SelectSession(session)))
        }
        NextStep::Retry | NextStep::Refresh if retryable => Some(("Try again", act())),
        NextStep::Retry
        | NextStep::Refresh
        | NextStep::UpdateApp
        | NextStep::UpdateMaster
        | NextStep::RestartMaster { .. }
        | NextStep::ReviewBilling
        | NextStep::ReviewWorkspace => None,
    }
}
