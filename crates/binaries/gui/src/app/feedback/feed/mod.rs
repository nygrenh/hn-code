//! The card lane's store: key-unique, bounded, and fed only through `report`.
use crate::prelude::*;

use std::mem::Discriminant;
use std::num::NonZeroU16;
use std::time::Instant;

use client_runtime::LocalStoreOperation;
use client_state::re_exports::{MasterId, SessionId, Timestamp};
use client_state::view::{AttentionState, MutationKind, NotifyKind, Q, Target};

use client_state::view::PlanStanding;
use id_base::{PlanId, SummaryChoiceId};

use crate::app::Severity;
use crate::model::Model;

use super::event::{AppTrouble, Event, Hint, LocalOperation, MasterTrouble};
use super::route::Urgency;
use super::viewer::{Place, Viewer};

/// Cards kept at once; a passing card is evicted first.
pub(crate) const MAX_CARDS: usize = 8;
/// Cards drawn at once; the rest sit behind the "+N more" chip.
pub(crate) const MAX_VISIBLE: usize = 3;

/// Identifies a card for dismissal.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct CardId(u64);

/// What makes two events one card.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Key {
    Ask(Q<SessionId>),
    News(Q<SessionId>),
    SessionTrouble(Q<SessionId>, Discriminant<client_state::view::ClientEvent>),
    MasterTrouble(MasterId, Discriminant<client_state::view::ClientEvent>),
    Other(Discriminant<client_state::view::ClientEvent>),
    Identity(MasterId),
    Credential(MasterId),
    Store(Option<MasterId>, LocalStoreOperation),
    Local(Discriminant<LocalOperation>),
    Request(Option<Target>, Option<MutationKind>),
    Refused(Q<SessionId>),
    ChoiceEnded(Q<SessionId>),
    Link,
    Task,
    State,
    Renderer,
    Stall,
    Hint(Hint),
    Undo,
}

/// The key of `event`.
pub(crate) fn key(event: &Event) -> Key {
    use client_state::view::ClientEvent as C;
    match event {
        Event::Attention(note) if matches!(note.kind, NotifyKind::AwaitingApproval { .. }) => {
            Key::Ask(note.session)
        }
        Event::Attention(note) => Key::News(note.session),
        Event::Client(client) => {
            let kind = std::mem::discriminant(&**client);
            match &**client {
                C::IntegrityFailed { session, .. }
                | C::UpgradeRequired { session, .. }
                | C::SessionGone { session } => Key::SessionTrouble(*session, kind),
                C::OutboxVolatile { master }
                | C::UpgradeRequiredByFrame { master, .. }
                | C::Protocol { master, .. }
                | C::PairingRequired { master } => Key::MasterTrouble(*master, kind),
                _ => Key::Other(kind),
            }
        }
        Event::Master(master, MasterTrouble::Identity) => Key::Identity(*master),
        Event::Master(master, MasterTrouble::Credential) => Key::Credential(*master),
        Event::Store(master, op) => Key::Store(*master, *op),
        Event::Local(local) => Key::Local(std::mem::discriminant(&local.operation)),
        Event::Request(request) => Key::Request(request.target, request.context),
        Event::Refused(session, _) => Key::Refused(*session),
        Event::ChoiceEnded(session, _) => Key::ChoiceEnded(*session),
        Event::App(AppTrouble::Link(_)) => Key::Link,
        Event::App(AppTrouble::Task) => Key::Task,
        Event::App(AppTrouble::State(_)) => Key::State,
        Event::App(AppTrouble::Renderer(_)) => Key::Renderer,
        Event::App(AppTrouble::Stalled(_)) => Key::Stall,
        Event::Hint(hint) => Key::Hint(*hint),
        Event::Undo(_) => Key::Undo,
    }
}

/// When a card goes away on its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Lifetime {
    /// At this instant.
    Until(Instant),
    /// When what it asks for is answered.
    UntilResolved,
    /// Only when the user dismisses it.
    UntilDismissed,
}

/// How many events a card stands for; saturates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Count(NonZeroU16);

impl Count {
    const ONE: Self = Self(NonZeroU16::MIN);

    fn bump(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// The number of events.
    pub(crate) const fn get(self) -> u16 {
        self.0.get()
    }
}

/// One shown card.
#[derive(Clone, Debug)]
pub(crate) struct Card {
    id: CardId,
    key: Key,
    pub(crate) event: Event,
    pub(crate) severity: Severity,
    pub(crate) urgency: Urgency,
    pub(crate) lifetime: Lifetime,
    pub(crate) count: Count,
    pub(crate) place: Option<Place>,
    pub(crate) at: Option<Timestamp>,
    /// Whether a model showed what the card asks for still waiting.
    waited: bool,
}

impl Card {
    /// Its id.
    pub(crate) const fn id(&self) -> CardId {
        self.id
    }

    /// The text a card shows as its title: the wording, counted.
    pub(crate) fn counted(&self, text: String) -> String {
        match self.count.get() {
            1 => text,
            n => format!("{text} ×{n}"),
        }
    }
}

/// What a new card is made of.
#[derive(Clone, Debug)]
pub(crate) struct Draft {
    pub(crate) event: Event,
    pub(crate) severity: Severity,
    pub(crate) urgency: Urgency,
    pub(crate) lifetime: Lifetime,
    pub(crate) place: Option<Place>,
}

/// The cards, oldest first; the only way in is [`Feed::report`].
#[derive(Clone, Debug, Default)]
pub(crate) struct Feed {
    cards: Vec<Card>,
    next: u64,
}

impl Feed {
    /// Inserts `draft`, or merges it into the card with its key: the count grows, the
    /// newest event wins, the lifetime restarts and the card moves to the newest slot.
    pub(crate) fn report(&mut self, draft: Draft) -> CardId {
        let key = key(&draft.event);
        let (id, count) = match self.cards.iter().position(|card| card.key == key) {
            Some(at) => {
                let old = self.cards.remove(at);
                (
                    old.id,
                    if key == Key::Undo {
                        Count::ONE
                    } else {
                        old.count.bump()
                    },
                )
            }
            None => {
                self.next = self.next.saturating_add(1);
                (CardId(self.next), Count::ONE)
            }
        };
        self.cards.push(Card {
            id,
            key,
            event: draft.event,
            severity: draft.severity,
            urgency: draft.urgency,
            lifetime: draft.lifetime,
            count,
            place: draft.place,
            at: Timestamp::now().ok(),
            waited: false,
        });
        while self.cards.len() > MAX_CARDS {
            let at = self
                .cards
                .iter()
                .position(|card| card.urgency == Urgency::Passing)
                .unwrap_or(0);
            self.cards.remove(at);
        }
        id
    }

    /// Removes a card.
    pub(crate) fn dismiss(&mut self, id: CardId) -> Option<Card> {
        let at = self.cards.iter().position(|card| card.id == id)?;
        Some(self.cards.remove(at))
    }

    /// The card with `id`.
    pub(crate) fn get(&self, id: CardId) -> Option<&Card> {
        self.cards.iter().find(|card| card.id == id)
    }

    /// Drops the undo card.
    pub(crate) fn drop_undo(&mut self) {
        self.cards.retain(|card| card.key != Key::Undo);
    }

    /// Drops cards past their deadline; returns whether any went.
    pub(crate) fn expire(&mut self, now: Instant) -> bool {
        let before = self.cards.len();
        self.cards
            .retain(|card| !matches!(card.lifetime, Lifetime::Until(at) if at <= now));
        self.cards.len() != before
    }

    /// Drops cards whose place the user sees or whose ask `model` shows answered.
    pub(crate) fn reconcile(&mut self, viewer: &Viewer, model: &Model) {
        self.cards.retain_mut(|card| {
            let seen = card.place.is_some_and(|place| viewer.sees(place));
            !seen && !(card.lifetime == Lifetime::UntilResolved && answered(card, model))
        });
    }

    /// The earliest deadline: what one timer waits for.
    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.cards
            .iter()
            .filter_map(|card| match card.lifetime {
                Lifetime::Until(at) => Some(at),
                Lifetime::UntilResolved | Lifetime::UntilDismissed => None,
            })
            .min()
    }

    /// Cards to draw, oldest first, at most `limit`: sticky ones first, then the newest.
    pub(crate) fn visible(&self, limit: usize) -> Vec<&Card> {
        let mut ranked: Vec<_> = self.cards.iter().enumerate().collect();
        ranked.sort_by_key(|(at, card)| (card.urgency != Urgency::Sticky, std::cmp::Reverse(*at)));
        ranked.truncate(limit);
        ranked.sort_by_key(|(at, _)| *at);
        ranked.into_iter().map(|(_, card)| card).collect()
    }

    /// How many cards there are.
    pub(crate) fn len(&self) -> usize {
        self.cards.len()
    }

    /// Whether there are none.
    pub(crate) fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    /// The newest card.
    #[cfg(test)]
    pub(crate) fn latest(&self) -> Option<&Card> {
        self.cards.last()
    }

    /// All cards, oldest first.
    #[cfg(test)]
    pub(crate) fn cards(&self) -> &[Card] {
        &self.cards
    }

    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.cards.clear();
    }
}

/// Whether `card` asks for approvals that `model` shows answered; one card stands for
/// every approval waiting in its session.
fn answered(card: &mut Card, model: &Model) -> bool {
    let Event::Attention(note) = &card.event else {
        return false;
    };
    let approval = match &note.kind {
        NotifyKind::AwaitingApproval { approval, .. } => approval,
        NotifyKind::AwaitingChoice { choice, .. } => {
            let (session, choice) = (note.session, *choice);
            return choice_answered(card, model, session, choice);
        }
        NotifyKind::PlanReady { plan, .. } => {
            let (session, plan) = (note.session, *plan);
            return plan_answered(card, model, session, plan);
        }
        NotifyKind::TurnFinished { .. }
        | NotifyKind::TurnFailed { .. }
        | NotifyKind::Interrupted { .. } => return false,
    };
    let entry = model
        .attention
        .entries
        .iter()
        .find(|entry| entry.session == note.session);
    let view = model.transcript(note.session);
    if entry.is_some_and(|e| matches!(e.state, AttentionState::AwaitingApproval { .. }))
        || view.is_some_and(|view| view.pending_approvals().next().is_some())
    {
        card.waited = true;
        return false;
    }
    // A model older than the ask shows nothing waiting either, so it needs a sign.
    card.waited
        || entry.is_some_and(|e| e.resolved.is_some_and(|r| r.approval == *approval))
        || view.is_some_and(|view| {
            view.turns
                .iter()
                .flat_map(|turn| turn.tool_calls())
                .any(|call| call.approval.as_ref().is_some_and(|a| a.id == *approval))
        })
}

/// Whether `model` shows that `choice` ended; a model older than it says nothing.
fn choice_answered(
    card: &mut Card,
    model: &Model,
    session: Q<SessionId>,
    choice: SummaryChoiceId,
) -> bool {
    let entries = model.attention.entries.iter();
    let waits = entries.filter(|entry| entry.session == session).any(|entry| {
        matches!(&entry.state, AttentionState::AwaitingChoice { choice: it, .. } if *it == choice)
    });
    let view = model.transcript(session);
    let known = view.and_then(|view| view.choices.get(choice));
    if waits || known.is_some_and(|choice| choice.ended.is_none()) {
        card.waited = true;
        return false;
    }
    card.waited || known.is_some()
}

/// Whether `model` shows that `plan` no longer waits; a model older than it says nothing.
fn plan_answered(card: &mut Card, model: &Model, session: Q<SessionId>, plan: PlanId) -> bool {
    let entries = model.attention.entries.iter();
    let waits = entries.filter(|entry| entry.session == session).any(
        |entry| matches!(&entry.state, AttentionState::PlanReady { plan: it, .. } if *it == plan),
    );
    let standing = model
        .transcript(session)
        .and_then(|view| view.plan_standing(plan));
    if waits || standing == Some(PlanStanding::Proposed) {
        card.waited = true;
        return false;
    }
    card.waited || standing.is_some()
}
