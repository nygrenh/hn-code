//! `hn-code-client-runtime` against this endpoint for summaries: write one, undo it, bring it
//! back, and be told why one is refused.

use std::sync::Arc;

use client_runtime::re_exports::{
    ClientConfig,
    view::{
        ContextChoice, Delivery, DeltaPreference, FailureClass, FollowMode, Intent, IntentReply,
        ItemKind, ItemState, ModelServerSettings, ModelServerView, Mutation, Q, QueueOrder,
        SessionStatus, SummaryState, TurnOverrides, TurnPhase, TurnState, UsageFreshness,
    },
};
use id_base::{ContextRootId, ServerAddress, SessionId};
use protocol::{
    ClientBody, EnqueueSelectContextRoot, NotFoundEntity, SelectContextRootItem, ServerBody,
    WireCodec,
};
use tokio::sync::Semaphore;

use crate::{
    client::Client,
    e2e::{Connected, completed, session_view},
    fixture::{Master, Step, bounded, text_round},
    key,
};

const SUMMARY: &str = "## Goal\nTidy.\n## What the user asked for\nTidying.\n## Decisions\nNone\n\
## State of the work\nHalf done.\n## Files\na.rs\n## Open steps\nThe rest.\n## Useful results\nNone";

async fn mutate(connected: &mut Connected, mutation: Mutation) -> IntentReply {
    let intent = connected.handle.intent(Intent::Mutate(mutation)).unwrap();
    completed(&mut connected.events, intent).await
}

/// Sends a message and waits for the reply.
async fn talk(connected: &mut Connected, session: Q<SessionId>, text: &str, turns: usize) {
    let send = Mutation::SendTurn {
        session,
        markdown: text.to_owned(),
        overrides: TurnOverrides::default(),
        delivery: Delivery::NextTurn,
    };
    mutate(connected, send).await;
    session_view(&mut connected.handle, session, |view| {
        let mut all = view.turns.iter();
        view.turns.len() == turns && all.all(|it| matches!(it.state, TurnState::Finished(_)))
    })
    .await;
}

async fn choose(connected: &mut Connected, session: Q<SessionId>, choice: ContextChoice) {
    let ContextChoice { turn, root } = choice;
    let select = Mutation::SelectContextRoot {
        session,
        turn,
        root,
    };
    mutate(connected, select).await;
    session_view(&mut connected.handle, session, |view| {
        let current = |(_, fresh)| fresh == UsageFreshness::Current;
        view.current_root().map(|it| it.id) == root && view.context_usage().is_some_and(current)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_summarises_undoes_and_restores() {
    bounded(async {
        let master = Master::start().await;
        let provider = &master.factory.provider;
        let mut connected = Connected::start(&master, ClientConfig::default()).await;
        let shown = connected.session(&master).await;
        let open = Intent::OpenSession {
            session: shown,
            deltas: DeltaPreference::On,
            follow: FollowMode::Live,
        };
        connected.handle.intent(open).unwrap();
        let queue = Intent::OpenQueue {
            session: shown,
            include_terminal: 16,
        };
        connected.handle.intent(queue).unwrap();
        for (turns, text) in ["tidy up", "go on"].into_iter().enumerate() {
            provider.push(text_round(&"x".repeat(6_000)));
            talk(&mut connected, shown, text, turns + 1).await;
        }
        let before = connected
            .handle
            .snapshot()
            .session(shown)
            .unwrap()
            .total_usage();

        provider.push(text_round(SUMMARY));
        let summarise = |focus: Option<&str>| Mutation::Summarise {
            session: shown,
            focus: focus.map(str::to_owned),
        };
        let reply = mutate(&mut connected, summarise(Some("the parser"))).await;
        let IntentReply::Enqueued(item, _) = reply else {
            panic!("queued, not {reply:?}");
        };
        assert_eq!(
            (item.kind, item.preview.as_str()),
            (ItemKind::Summarise, "the parser")
        );
        session_view(&mut connected.handle, shown, |view| {
            let written = |state: &SummaryState| matches!(state, SummaryState::Written { .. });
            view.summaries
                .runs
                .first()
                .is_some_and(|run| written(&run.state))
        })
        .await;
        let view = connected.handle.snapshot().session(shown).unwrap().clone();
        assert!(view.total_usage().output > before.output, "its cost counts");
        let undo = view.undo_root().expect("it can be undone");
        choose(&mut connected, shown, undo).await;
        let view = connected.handle.snapshot().session(shown).unwrap().clone();
        choose(
            &mut connected,
            shown,
            view.redo_root().expect("and restored"),
        )
        .await;

        // Nothing came since, so another one is refused and says why.
        mutate(&mut connected, summarise(None)).await;
        let refused = session_failure(&mut connected, shown).await;
        assert_eq!(
            refused,
            (
                FailureClass::Rejected,
                String::from("There is nothing new to summarise. The newest response always stays as it is, so try again after the next one.")
            )
        );
        session_view(&mut connected.handle, shown, |view| {
            view.status == SessionStatus::Idle
        })
        .await;
        connected.stop().await;
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_summary_in_the_queue_of_its_model_says_how_many_are_ahead() {
    bounded(async {
        let master = Master::start().await;
        let provider = &master.factory.provider;
        let mut connected = Connected::start(&master, ClientConfig::default()).await;
        let shown = connected.session(&master).await;
        let open = Intent::OpenSession {
            session: shown,
            deltas: DeltaPreference::On,
            follow: FollowMode::Live,
        };
        connected.handle.intent(open).unwrap();
        for (turns, text) in ["tidy up", "go on"].into_iter().enumerate() {
            provider.push(text_round(&"x".repeat(6_000)));
            talk(&mut connected, shown, text, turns + 1).await;
        }
        let address = ServerAddress::of_url("https://api.openai.com").unwrap();
        let one = Intent::SetModelServer {
            master: shown.master(),
            server: ModelServerView {
                address,
                settings: ModelServerSettings {
                    requests_at_once: Some(1),
                    order: QueueOrder::ToEnd,
                    first_token_secs: 60,
                },
            },
        };
        let one = connected.handle.intent(one).unwrap();
        completed(&mut connected.events, one).await;

        let gate = Arc::new(Semaphore::new(0));
        let mut held = vec![Step::Gate(Arc::clone(&gate))];
        held.extend(text_round("elsewhere"));
        let sent = provider.user_texts().len();
        provider.push(held);
        provider.push(text_round(SUMMARY));
        let mut other = Client::paired(&master, WireCodec::Json).await;
        let busy = crate::session(&master, &mut other).await;
        let sending = other.request(crate::turn(busy, "hello")).await;
        assert!(matches!(sending, ServerBody::Enqueued(_)), "{sending:?}");
        while provider.user_texts().len() == sent {
            tokio::task::yield_now().await;
        }
        let summarise = Mutation::Summarise {
            session: shown,
            focus: None,
        };
        mutate(&mut connected, summarise).await;
        let queued = SummaryState::Running {
            phase: Some(TurnPhase::QueuedForModel),
            ahead: Some(1),
        };
        session_view(&mut connected.handle, shown, |view| {
            view.summaries
                .running()
                .is_some_and(|run| run.state == queued)
        })
        .await;
        gate.add_permits(1);
        session_view(&mut connected.handle, shown, |view| {
            let last = view.summaries.runs.last();
            last.is_some_and(|run| matches!(run.state, SummaryState::Written { .. }))
        })
        .await;
        connected.stop().await;
        master.stop().await;
    })
    .await;
}

/// The class and message of the newest item that failed.
async fn session_failure(
    connected: &mut Connected,
    session: Q<SessionId>,
) -> (FailureClass, String) {
    loop {
        let snapshot = connected.handle.snapshot();
        let failed = snapshot.queue(session).and_then(|queue| {
            let rows = queue.lanes.iter().flat_map(|lane| &lane.entries);
            let mut items = rows.filter_map(|row| row.item());
            items.find(|item| item.state == ItemState::Failed).cloned()
        });
        if let Some(item) = failed {
            let message = item.outcome_message.unwrap_or_default();
            return (item.failure_class.unwrap(), message);
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_root_or_turn_is_refused_at_once() {
    bounded(async {
        let master = Master::start().await;
        let mut client =
            crate::client::Client::paired(&master, protocol::WireCodec::Postcard).await;
        let session = crate::session(&master, &mut client).await;
        client.request(crate::turn(session, "hello")).await;
        let select = |turn_id, context_root_id| {
            ClientBody::EnqueueSelectContextRoot(EnqueueSelectContextRoot {
                session_id: session,
                idempotency_key: key(),
                item: SelectContextRootItem {
                    turn_id,
                    context_root_id,
                },
            })
        };
        let turn = id_base::TurnId::random().unwrap();
        let root = Some(ContextRootId::random().unwrap());
        let refused = client.request(select(turn, root)).await;
        assert_eq!(
            crate::lifecycle::not_found(refused),
            NotFoundEntity::CONTEXT_ROOT
        );
        let refused = client.request(select(turn, None)).await;
        assert_eq!(crate::lifecycle::not_found(refused), NotFoundEntity::TURN);
        master.stop().await;
    })
    .await;
}
