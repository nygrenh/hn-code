//! Attention feed lifecycle, notifications to the embedder, and approval answers.

use hn_code_client_runtime::re_exports::MasterId;
use hn_code_client_runtime::re_exports::view::{
    Actor, ApprovalDecision, ApprovalState, ClientEvent, Intent, IntentFailure, IntentId,
    IntentReply, IntentStatus, Mutation, NotifyKind, Q, ReadRequest,
};
use hn_code_client_runtime::{
    AttentionFeed, ClientHandle, EventStream, RuntimeConfig, RuntimeEvent,
};
use protocol::ClientBody;

use crate::common::{Fixture, bounded, config, deadline, wait_event, wait_for, wait_ready};
use crate::fake::{APPROVAL, ATTENTION_CURSOR, FakeMaster, Options, SESSION, Seen};

fn respond(master: MasterId) -> Intent {
    Intent::Mutate(Mutation::RespondApproval {
        session: Q::new(master, SESSION),
        approval: APPROVAL,
        decision: ApprovalDecision::Approve,
        remember: None,
    })
}

/// The final status of `id`, collecting every notification seen on the way.
async fn outcome(events: &mut EventStream, id: IntentId, notified: &mut u32) -> IntentStatus {
    wait_event(events, |event| match event {
        RuntimeEvent::Client(ClientEvent::Notify(_)) => {
            *notified += 1;
            None
        }
        RuntimeEvent::Client(ClientEvent::Intent {
            id: found, status, ..
        }) if found == id && !matches!(status, IntentStatus::Queued) => Some(status),
        _ => None,
    })
    .await
}

async fn waiting_for_approval(handle: &mut ClientHandle, master: MasterId) {
    wait_for(handle, |snapshot| {
        snapshot
            .master(master)
            .is_some_and(|state| state.attention().awaiting_approval().count() == 1)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attention_notifies_the_embedder_once_across_a_reconnect() {
    bounded(async {
        let mut fake = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        fixture.paired_with(&fake);
        let (runtime, mut events) = fixture.start(config()).await;
        let mut handle = runtime.handle();
        let kind = wait_event(&mut events, |event| match event {
            RuntimeEvent::Client(ClientEvent::Notify(notification)) => Some(notification.kind),
            _ => None,
        })
        .await;
        assert_eq!(
            kind,
            NotifyKind::AwaitingApproval {
                approval: APPROVAL,
                count: 1,
                tool: String::from("run_command"),
            }
        );
        waiting_for_approval(&mut handle, fake.id()).await;

        fake.close_all();
        let resumed = fake
            .expect(|seen| match seen {
                Seen::Frame {
                    body: ClientBody::SubscribeAttention(subscribe),
                    ..
                } if subscribe.from.is_some() => subscribe.from,
                _ => None,
            })
            .await;
        assert_eq!(resumed.seq, ATTENTION_CURSOR);
        // The fake replays the entry at the cursor; the answer below comes after it.
        let id = handle.intent(respond(fake.id())).unwrap();
        let mut notified = 0;
        let status = outcome(&mut events, id, &mut notified).await;
        assert!(matches!(
            status,
            IntentStatus::Completed(IntentReply::ApprovalResponded(..))
        ));
        assert_eq!(notified, 0, "replay did not notify again");
        waiting_for_approval(&mut handle, fake.id()).await;
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn second_client_answering_late_learns_who_won() {
    bounded(async {
        let fake = FakeMaster::start(Options::default()).await;
        let first = Fixture::new();
        first.paired_with(&fake);
        let second = Fixture::new();
        second.paired_with(&fake);
        let (runtime_a, mut events_a) = first.start(config()).await;
        let (runtime_b, mut events_b) = second.start(config()).await;
        let mut handle_a = runtime_a.handle();
        let mut handle_b = runtime_b.handle();
        wait_ready(&mut handle_a, fake.id()).await;
        wait_ready(&mut handle_b, fake.id()).await;
        let winner = handle_a
            .snapshot()
            .connection(fake.id())
            .and_then(|connection| connection.device.clone())
            .unwrap()
            .id;

        let mut notified = 0;
        let id = handle_a.intent(respond(fake.id())).unwrap();
        let status = outcome(&mut events_a, id, &mut notified).await;
        assert!(matches!(
            status,
            IntentStatus::Completed(IntentReply::ApprovalResponded(reply, _))
                if reply.by == Actor::Device(winner)
        ));
        let id = handle_b.intent(respond(fake.id())).unwrap();
        let status = outcome(&mut events_b, id, &mut notified).await;
        assert_eq!(
            status,
            IntentStatus::Failed(IntentFailure::ApprovalResolved {
                state: ApprovalState::Approved,
                by: Some(Actor::Device(winner)),
            })
        );
        runtime_a.shutdown(deadline()).await.unwrap();
        runtime_b.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attention_feed_off_never_subscribes() {
    bounded(async {
        let mut fake = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        fixture.paired_with(&fake);
        let quiet = RuntimeConfig {
            attention: AttentionFeed::Off,
            ..config()
        };
        let (runtime, _events) = fixture.start(quiet).await;
        let mut handle = runtime.handle();
        let snapshot = wait_for(&mut handle, |snapshot| {
            snapshot
                .master(fake.id())
                .is_some_and(|master| master.session_list().loaded)
        })
        .await;
        assert!(!snapshot.master(fake.id()).unwrap().attention().followed);
        // Frames reach the fake in order, so one sent after the subscriptions bounds them.
        handle
            .intent(Intent::Read(ReadRequest::ListDevices(fake.id())))
            .unwrap();
        let mut seen = Vec::new();
        fake.expect(|next| match next {
            Seen::Frame {
                body: ClientBody::ListDevices(_),
                ..
            } => Some(()),
            other => {
                seen.push(other);
                None
            }
        })
        .await;
        assert!(
            !seen.iter().any(|seen| matches!(
                seen,
                Seen::Frame {
                    body: ClientBody::SubscribeAttention(_),
                    ..
                }
            )),
            "no attention subscribe: {seen:?}"
        );
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}
