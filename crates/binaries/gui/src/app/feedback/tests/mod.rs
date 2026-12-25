//! The feed's invariants and the routing table.
#![expect(
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]
use crate::prelude::*;

use std::sync::Arc;
use std::time::{Duration, Instant};

use client_runtime::LocalStoreOperation;
use client_state::re_exports::{ItemId, MasterId, SessionId, TurnId};
use client_state::view::{
    ClientEvent, Effects, FailureClass, IntentFailure, MutationKind, Notification, NotifyKind, Q,
    Target,
};
use proptest::prelude::*;

use super::event::{AppTrouble, Event, Hint, LocalOperation, MasterTrouble, UndoOffer};
use super::feed::{Draft, Feed, Lifetime, MAX_CARDS};
use super::route::{Desktop, Surface, Urgency, lifetime, place, route};
use super::viewer::{Place, Viewer, Window};
use crate::app::{Severity, undo::UndoToken};
use crate::model::Model;

fn model() -> Model {
    crate::demo::model().unwrap()
}

fn session(model: &Model) -> Q<SessionId> {
    model.list.sessions[0].id
}

fn attention(model: &Model, kind: NotifyKind) -> Event {
    let row = &model.list.sessions[0];
    Event::Attention(Notification {
        session: row.id,
        project: row.project,
        kind,
    })
}

fn failed(n: u8) -> NotifyKind {
    NotifyKind::TurnFailed {
        turn: TurnId::from_bytes([n; 16]),
        class: FailureClass::ProviderTimeout,
    }
}

/// One event of every variant, with the payloads that make distinct keys.
fn plan_ready() -> NotifyKind {
    NotifyKind::PlanReady {
        plan: id_base::PlanId::from_bytes([1; 16]),
        title: "Add retry".into(),
    }
}

fn every_event(model: &Model) -> Vec<Event> {
    let master = model.masters[0].id;
    let session = session(model);
    let error = || Arc::new(gui_err!(Runtime, "boom"));
    vec![
        attention(
            model,
            NotifyKind::AwaitingApproval {
                approval: client_state::re_exports::ApprovalId::from_bytes([1; 16]),
                tool: "run".into(),
                count: 1,
            },
        ),
        attention(model, failed(1)),
        Event::Client(Box::new(ClientEvent::OutboxVolatile { master })),
        Event::Client(Box::new(ClientEvent::SessionGone { session })),
        Event::Client(Box::new(ClientEvent::PairingRequired { master })),
        Event::Master(master, MasterTrouble::Identity),
        Event::Master(master, MasterTrouble::Credential),
        Event::Store(Some(master), LocalStoreOperation::Load),
        Event::local(LocalOperation::SaveUi, error()),
        Event::local(LocalOperation::Submit, error()),
        Event::request(
            IntentFailure::Abandoned,
            Some(MutationKind::RenameSession),
            Some(Target::Session(session)),
            Some(master),
        ),
        Event::App(AppTrouble::Link(crate::app::LinkDown::Stopped)),
        Event::App(AppTrouble::Task),
        Event::App(AppTrouble::Renderer(crate::renderer::Backend::Software)),
        Event::Hint(Hint::UndoUnavailable),
        Event::Refused(session, client_present::Wording::label("Not summarised")),
        Event::Undo(UndoOffer {
            token: UndoToken::new(1),
            label: "Session archived".into(),
            expires: Instant::now() + Duration::from_secs(8),
        }),
    ]
}

fn draft(event: Event, urgency: Urgency, lifetime: Lifetime) -> Draft {
    Draft {
        place: place(&event),
        event,
        severity: Severity::Error,
        urgency,
        lifetime,
    }
}

fn sticky(event: Event) -> Draft {
    draft(event, Urgency::Sticky, Lifetime::UntilDismissed)
}

#[test]
fn every_event_reported_twice_makes_one_card_counted_twice() {
    let model = model();
    for event in every_event(&model) {
        let mut feed = Feed::default();
        let first = feed.report(sticky(event.clone()));
        let second = feed.report(sticky(event.clone()));
        assert_eq!(feed.len(), 1, "{event:?}");
        assert_eq!(first, second, "the card keeps its id");
        let count = feed.cards()[0].count.get();
        let undo = matches!(event, Event::Undo(_));
        assert_eq!(count, if undo { 1 } else { 2 }, "{event:?}");
    }
}

#[test]
fn distinct_events_keep_distinct_cards() {
    let model = model();
    let mut feed = Feed::default();
    let events = every_event(&model);
    for event in &events {
        feed.report(sticky(event.clone()));
    }
    assert_eq!(feed.len(), events.len().min(MAX_CARDS));
}

#[test]
fn a_full_lane_evicts_the_oldest_passing_card_before_any_sticky_one() {
    let model = model();
    let mut feed = Feed::default();
    let master = model.masters[0].id;
    feed.report(sticky(Event::Master(master, MasterTrouble::Identity)));
    let now = Instant::now();
    for n in 0..u8::try_from(MAX_CARDS + 3).unwrap() {
        let other = MasterId::from_static_pub(&[n + 40; 32]);
        feed.report(draft(
            Event::Client(Box::new(ClientEvent::OutboxVolatile { master: other })),
            Urgency::Passing,
            Lifetime::Until(now + Duration::from_secs(60)),
        ));
    }
    assert_eq!(feed.len(), MAX_CARDS);
    assert!(
        matches!(feed.cards()[0].event, Event::Master(..)),
        "the sticky card stays"
    );
}

#[test]
fn passing_cards_expire_at_their_deadline_and_sticky_ones_never_do() {
    let model = model();
    let mut feed = Feed::default();
    let now = Instant::now();
    feed.report(draft(
        attention(&model, failed(1)),
        Urgency::Passing,
        Lifetime::Until(now + Duration::from_secs(10)),
    ));
    feed.report(sticky(Event::Hint(Hint::UndoUnavailable)));
    assert_eq!(feed.next_deadline(), Some(now + Duration::from_secs(10)));
    assert!(!feed.expire(now + Duration::from_secs(9)));
    assert!(feed.expire(now + Duration::from_secs(10)));
    assert_eq!(feed.len(), 1);
    assert_eq!(feed.next_deadline(), None);
    assert!(!feed.expire(now + Duration::from_secs(3600)));
}

#[test]
fn a_repeat_restarts_the_lifetime() {
    let model = model();
    let mut feed = Feed::default();
    let now = Instant::now();
    for secs in [10, 20] {
        feed.report(draft(
            attention(&model, failed(1)),
            Urgency::Passing,
            Lifetime::Until(now + Duration::from_secs(secs)),
        ));
    }
    assert_eq!(feed.next_deadline(), Some(now + Duration::from_secs(20)));
}

#[test]
fn the_lane_shows_sticky_cards_first_then_the_newest() {
    let model = model();
    let mut feed = Feed::default();
    let now = Instant::now();
    feed.report(sticky(Event::Master(
        model.masters[0].id,
        MasterTrouble::Identity,
    )));
    for n in 0..4u8 {
        feed.report(draft(
            Event::Client(Box::new(ClientEvent::OutboxVolatile {
                master: MasterId::from_static_pub(&[n + 60; 32]),
            })),
            Urgency::Passing,
            Lifetime::Until(now + Duration::from_secs(60)),
        ));
    }
    let shown = feed.visible(3);
    assert_eq!(shown.len(), 3);
    assert!(matches!(shown[0].event, Event::Master(..)), "sticky stays");
    assert_eq!(
        shown[2].id(),
        feed.cards()[4].id(),
        "the newest is last, the oldest passing ones are hidden"
    );
}

#[derive(Clone, Debug)]
enum Op {
    Report(usize),
    Dismiss(usize),
    Expire(u64),
    Reconcile(bool),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (0..16usize).prop_map(Op::Report),
        (0..16usize).prop_map(Op::Dismiss),
        (0..30u64).prop_map(Op::Expire),
        any::<bool>().prop_map(Op::Reconcile),
    ]
}

proptest! {
    #[test]
    fn keys_stay_unique_and_the_lane_bounded(ops in proptest::collection::vec(op(), 0..80)) {
        let model = model();
        let events = every_event(&model);
        let start = Instant::now();
        let mut feed = Feed::default();
        let mut clock = start;
        for op in ops {
            match op {
                Op::Report(at) => {
                    let event = events[at % events.len()].clone();
                    let delivery = route(&event, &Viewer::idle(Window::Away), &model);
                    if let Surface::Toast(urgency) = delivery.surface {
                        feed.report(draft(
                            event.clone(),
                            urgency,
                            lifetime(&event, delivery, clock),
                        ));
                    }
                }
                Op::Dismiss(at) => {
                    if let Some(card) = feed.cards().get(at) {
                        let id = card.id();
                        feed.dismiss(id);
                    }
                }
                Op::Expire(secs) => {
                    clock += Duration::from_secs(secs);
                    feed.expire(clock);
                    prop_assert!(feed.cards().iter().all(
                        |card| !matches!(card.lifetime, Lifetime::Until(at) if at <= clock)
                    ));
                }
                Op::Reconcile(focused) => {
                    let window = if focused { Window::Focused } else { Window::Away };
                    let viewer = Viewer::viewing(window, session(&model));
                    feed.reconcile(&viewer, &model);
                    prop_assert!(feed.cards().iter().all(
                        |card| !card.place.is_some_and(|place| viewer.sees(place))
                    ));
                }
            }
            prop_assert!(feed.len() <= MAX_CARDS);
            let ids: Vec<_> = feed.cards().iter().map(|card| card.id()).collect();
            let mut unique = ids.clone();
            unique.sort_by_key(|id| format!("{id:?}"));
            unique.dedup();
            prop_assert_eq!(unique.len(), ids.len());
        }
    }
}

/// What `route` says for `event` in a given view.
fn delivery(event: &Event, window: Window, viewing: bool) -> (Surface, Desktop) {
    let model = model();
    let viewer = if viewing {
        Viewer::viewing(window, session(&model))
    } else {
        Viewer::idle(window)
    };
    let delivery = route(event, &viewer, &model);
    (delivery.surface, delivery.desktop)
}

#[test]
fn routing_table_for_session_news() {
    use Desktop::{Never, WhenAway};
    use Surface::{Ambient, Nothing, Toast};
    use Urgency::{Passing, Sticky};

    let model = model();
    let ask = attention(
        &model,
        NotifyKind::AwaitingApproval {
            approval: client_state::re_exports::ApprovalId::from_bytes([1; 16]),
            tool: "run".into(),
            count: 1,
        },
    );
    let plan = attention(&model, plan_ready());
    let finished = attention(
        &model,
        NotifyKind::TurnFinished {
            turn: TurnId::from_bytes([1; 16]),
        },
    );
    let failure = attention(&model, failed(1));
    let interrupted = attention(
        &model,
        NotifyKind::Interrupted {
            item: ItemId::from_bytes([1; 16]),
            effects: Effects::Possible,
        },
    );
    // (event, away and elsewhere, focused and elsewhere, focused and in view)
    let table = [
        (
            &ask,
            (Toast(Sticky), WhenAway),
            (Toast(Sticky), WhenAway),
            (Nothing, WhenAway),
        ),
        (
            &plan,
            (Toast(Sticky), WhenAway),
            (Toast(Sticky), WhenAway),
            (Nothing, WhenAway),
        ),
        (
            &finished,
            (Ambient, WhenAway),
            (Ambient, WhenAway),
            (Ambient, WhenAway),
        ),
        (
            &failure,
            (Toast(Passing), WhenAway),
            (Toast(Passing), WhenAway),
            (Nothing, WhenAway),
        ),
        (
            &interrupted,
            (Toast(Passing), Never),
            (Toast(Passing), Never),
            (Nothing, Never),
        ),
    ];
    for (event, away, elsewhere, in_view) in table {
        assert_eq!(delivery(event, Window::Away, false), away, "{event:?}");
        assert_eq!(
            delivery(event, Window::Focused, false),
            elsewhere,
            "{event:?}"
        );
        assert_eq!(delivery(event, Window::Focused, true), in_view, "{event:?}");
        // Away, even the open conversation is not seen.
        assert_eq!(delivery(event, Window::Away, true), away, "{event:?}");
    }
}

#[test]
fn routing_table_for_everything_else() {
    use Surface::Toast;
    use Urgency::{Passing, Sticky};

    let model = model();
    let urgency = |event: &Event| match delivery(event, Window::Focused, true).0 {
        Toast(urgency) => urgency,
        other => panic!("{event:?} routes to {other:?}"),
    };
    for event in every_event(&model) {
        if matches!(event, Event::Attention(_)) {
            continue;
        }
        let expected = match &event {
            Event::Client(_)
            | Event::Master(..)
            | Event::Store(..)
            | Event::App(AppTrouble::Link(_) | AppTrouble::Task) => Sticky,
            Event::Local(local) if !matches!(local.operation, LocalOperation::OpenLink) => Sticky,
            Event::Attention(_)
            | Event::Local(_)
            | Event::Request(_)
            | Event::App(_)
            | Event::Hint(_)
            | Event::Refused(..)
            | Event::ChoiceEnded(..)
            | Event::Undo(_) => Passing,
        };
        assert_eq!(urgency(&event), expected, "{event:?}");
        let never = delivery(&event, Window::Away, false).1;
        assert_eq!(never, Desktop::Never, "{event:?}");
    }
}

#[test]
fn lifetimes_follow_urgency_and_tone() {
    let model = model();
    let now = Instant::now();
    let life = |event: &Event| {
        let delivery = route(event, &Viewer::idle(Window::Away), &model);
        lifetime(event, delivery, now)
    };
    let ask = attention(
        &model,
        NotifyKind::AwaitingApproval {
            approval: client_state::re_exports::ApprovalId::from_bytes([1; 16]),
            tool: "run".into(),
            count: 1,
        },
    );
    assert_eq!(life(&ask), Lifetime::UntilResolved);
    let plan = attention(&model, plan_ready());
    assert_eq!(life(&plan), Lifetime::UntilResolved);
    assert_eq!(
        life(&Event::App(AppTrouble::Task)),
        Lifetime::UntilDismissed
    );
    assert_eq!(
        life(&attention(&model, failed(1))),
        Lifetime::Until(now + Duration::from_secs(10))
    );
    let deadline = now + Duration::from_secs(8);
    let undo = Event::Undo(UndoOffer {
        token: UndoToken::new(1),
        label: "x".into(),
        expires: deadline,
    });
    assert_eq!(life(&undo), Lifetime::Until(deadline));
}

#[test]
fn only_the_open_conversation_of_a_focused_window_is_seen() {
    let model = model();
    let one = session(&model);
    let other = model.list.sessions[1].id;
    let seen = Viewer::viewing(Window::Focused, one);
    assert!(seen.sees(Place::Conversation(one)));
    assert!(!seen.sees(Place::Conversation(other)));
    assert!(!Viewer::viewing(Window::Away, one).sees(Place::Conversation(one)));
}

#[test]
fn a_credential_failure_shows_inline_only_when_masters_is_in_view() {
    let model = model();
    let master = model.masters[0].id;
    let event = Event::Master(master, MasterTrouble::Credential);
    let route_in = |viewer: Viewer| route(&event, &viewer, &model).surface;
    assert_eq!(
        route_in(Viewer::in_masters(Window::Focused)),
        Surface::Nothing
    );
    assert_eq!(
        route_in(Viewer::in_masters(Window::Away)),
        Surface::Toast(Urgency::Sticky)
    );
    assert_eq!(
        route_in(Viewer::idle(Window::Focused)),
        Surface::Toast(Urgency::Sticky)
    );
}
