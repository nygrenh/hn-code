//! Followed queues in snapshots, and long messages uploaded over the real codec.

use hn_code_client_runtime::re_exports::view::{
    ClientEvent, Delivery, Intent, IntentReply, IntentStatus, LaneKind, Mutation, Q, TurnOverrides,
};
use hn_code_client_runtime::{EventStream, RuntimeEvent};

use crate::common::{Fixture, bounded, config, deadline, wait_event, wait_for, wait_ready};
use crate::fake::{FakeMaster, Options, SESSION};
use crate::fake_work::{QUEUE_CURSOR, QUEUED};

async fn finished(events: &mut EventStream, id: client_state::view::IntentId) -> IntentStatus {
    wait_event(events, |event| match event {
        RuntimeEvent::Client(ClientEvent::Intent { id: found, status })
            if found == id && !matches!(status, IntentStatus::Queued) =>
        {
            Some(status)
        }
        _ => None,
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn followed_queue_appears_in_snapshots_and_closing_drops_it() {
    bounded(async {
        let fake = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        fixture.paired_with(&fake);
        let (runtime, _events) = fixture.start(config()).await;
        let mut handle = runtime.handle();
        wait_ready(&mut handle, fake.id()).await;
        let session = Q::new(fake.id(), SESSION);
        handle
            .intent(Intent::OpenQueue {
                session,
                include_terminal: 4,
            })
            .unwrap();
        let snapshot = wait_for(&mut handle, |snapshot| {
            snapshot.queue(session).is_some_and(|queue| queue.loaded)
        })
        .await;
        let queue = snapshot.queue(session).unwrap();
        assert_eq!(queue.change_seq, QUEUE_CURSOR);
        let lane = queue.lane(LaneKind::Turn, None).unwrap();
        assert_eq!(
            lane.queued().map(|item| *item.id.id()).collect::<Vec<_>>(),
            [QUEUED]
        );
        handle.intent(Intent::CloseQueue(session)).unwrap();
        wait_for(&mut handle, |snapshot| snapshot.queue(session).is_none()).await;
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn long_message_is_uploaded_and_arrives_whole() {
    bounded(async {
        let fake = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        fixture.paired_with(&fake);
        let (runtime, mut events) = fixture.start(config()).await;
        let mut handle = runtime.handle();
        wait_ready(&mut handle, fake.id()).await;
        // Several chunks in postcard, and far past the inline limit.
        let text: String = (0..150_000_u32)
            .map(|index| char::from(b'a' + u8::try_from(index % 26).unwrap()))
            .collect();
        let id = handle
            .intent(Intent::Mutate(Mutation::SendTurn {
                session: Q::new(fake.id(), SESSION),
                markdown: text.clone(),
                overrides: TurnOverrides::default(),
                delivery: Delivery::NextTurn,
            }))
            .unwrap();
        let status = finished(&mut events, id).await;
        assert!(
            matches!(status, IntentStatus::Completed(IntentReply::Enqueued(..))),
            "{status:?}"
        );
        assert_eq!(fake.last_turn().as_deref(), Some(text.as_str()));
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}
