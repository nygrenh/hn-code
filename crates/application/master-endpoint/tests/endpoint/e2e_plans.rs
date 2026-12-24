//! `hn-code-client-runtime` against this endpoint for plans: the standing the client derives
//! from events and status is the one the master acts on, and usage stays current.

use std::time::Duration;

use client_runtime::re_exports::{
    ClientConfig,
    view::{
        ApprovalTimeoutChange, ContextUsage, Delivery, DeltaPreference, FollowMode, Intent,
        IntentReply, Mode, Mutation, PlanAnswer, PlanDecision, PlanStanding, PlanStart,
        ProfileChange, Q, SessionView, TurnOverrides, TurnState, UsageFreshness,
    },
};
use id_base::SessionId;
use protocol::WireCodec;

use crate::{
    approvals::script_round,
    client::Client,
    e2e::{Connected, completed, session_view},
    fixture::{Master, Step, bounded, start_block, text_round},
    session, turn,
};

async fn mutate(connected: &mut Connected, mutation: Mutation) -> IntentReply {
    let intent = connected.handle.intent(Intent::Mutate(mutation)).unwrap();
    completed(&mut connected.events, intent).await
}

fn send(session: Q<SessionId>, markdown: &str) -> Mutation {
    Mutation::SendTurn {
        session,
        markdown: markdown.to_owned(),
        overrides: TurnOverrides::default(),
        delivery: Delivery::NextTurn,
    }
}

fn standing(view: &SessionView) -> Option<PlanStanding> {
    view.plan_standing(view.plans.all.first()?.id)
}

async fn stands(connected: &mut Connected, session: Q<SessionId>, wanted: PlanStanding) {
    session_view(&mut connected.handle, session, |view| {
        standing(view) == Some(wanted)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_clients_standing_follows_the_masters_through_answers_and_branches() {
    bounded(async {
        let master = Master::start_with_runtime(|parts| parts.max_executing_sessions = 1).await;
        let provider = &master.factory.provider;
        provider.push(script_round("call-1", &["plan:Add retry"]));
        provider.push(text_round("here is the plan"));
        let config = ClientConfig {
            client_kind: String::from("cli"),
            backoff_min: Duration::from_millis(50),
            backoff_max: Duration::from_millis(200),
            ..ClientConfig::default()
        };
        let mut connected = Connected::start(&master, config).await;
        let shown = connected.session(&master).await;
        let open = Intent::OpenSession {
            session: shown,
            deltas: DeltaPreference::On,
            follow: FollowMode::Live,
        };
        connected.handle.intent(open).unwrap();
        let mode = Mutation::SetPolicy {
            session: shown,
            mode: Some(Mode::Plan),
            default_profile: ProfileChange::Keep,
            add_rules: Vec::new(),
            remove_rules: Vec::new(),
            approval_timeout: ApprovalTimeoutChange::Keep,
        };
        mutate(&mut connected, mode).await;
        mutate(&mut connected, send(shown, "plan it")).await;
        stands(&mut connected, shown, PlanStanding::Proposed).await;
        session_view(&mut connected.handle, shown, |view| {
            let finished = view
                .turns
                .iter()
                .all(|turn| matches!(turn.state, TurnState::Finished(_)));
            let current = |(usage, fresh): (&ContextUsage, _)| {
                fresh == UsageFreshness::Current && usage.head_seq >= view.head_seq
            };
            finished && view.context_usage().is_some_and(current)
        })
        .await;
        let view = connected.handle.snapshot().session(shown).unwrap().clone();
        let (plan, leaf) = (view.plans.all[0].id, view.active_leaf.unwrap());
        assert_eq!(view.plans.all[0].body, "1. Do it.");
        let answer = |answer| Mutation::RespondPlan {
            session: shown,
            plan,
            expected_leaf: leaf,
            answer,
        };

        // Another session holds the only place to run, so the start waits.
        provider.push(vec![start_block(), Step::Hang]);
        let mut other = Client::paired(&master, WireCodec::Postcard).await;
        let blocker = session(&master, &mut other).await;
        other.request(turn(blocker, "hold")).await;
        while !provider
            .user_texts()
            .iter()
            .any(|text| text.contains("hold"))
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let accept = PlanAnswer::Accept {
            start: PlanStart::Fresh,
            note: None,
        };
        let reply = mutate(&mut connected, answer(accept.clone())).await;
        let IntentReply::PlanResponded(responded, _) = reply else {
            panic!("expected a decision, got {reply:?}");
        };
        let PlanDecision::Accepted { item, .. } = responded.decision else {
            panic!("expected a start");
        };
        stands(&mut connected, shown, PlanStanding::Accepted).await;

        // The start is cancelled before it ran: only the master's status tells.
        let cancel = Mutation::CancelQueueItem {
            session: shown,
            item,
            expected_revision: None,
        };
        mutate(&mut connected, cancel).await;
        stands(&mut connected, shown, PlanStanding::Proposed).await;

        // It is accepted again, runs, and a look back at the plan's branch frees it.
        mutate(&mut connected, answer(accept)).await;
        stands(&mut connected, shown, PlanStanding::Accepted).await;
        provider.push(text_round("done"));
        let stop = protocol::ClientBody::Stop(protocol::Stop {
            session_id: blocker,
            scope: protocol::StopScope::RunningTurn,
            idempotency_key: crate::key(),
        });
        other.request(stop).await;
        session_view(&mut connected.handle, shown, |view| {
            let carried = view.plans.all[0].carried_by.first();
            let turn = carried.and_then(|turn| view.turn(*turn));
            let current = |(_, fresh)| fresh == UsageFreshness::Current;
            // A fresh start reads from a new root, and the usage value names the same one.
            turn.is_some_and(|turn| {
                turn.plan == Some(plan)
                    && turn.context_root.is_some()
                    && !matches!(turn.state, TurnState::Running { .. })
            }) && view.context_usage().is_some_and(current)
        })
        .await;
        stands(&mut connected, shown, PlanStanding::Accepted).await;
        let back = Mutation::SetActiveBranch {
            session: shown,
            leaf,
        };
        mutate(&mut connected, back).await;
        stands(&mut connected, shown, PlanStanding::Proposed).await;
        mutate(&mut connected, answer(PlanAnswer::Reject)).await;
        stands(&mut connected, shown, PlanStanding::Rejected).await;
        connected.stop().await;
        master.stop().await;
    })
    .await;
}
