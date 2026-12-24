//! Sessions through the runtime: a streamed turn, failure isolation, restart backoff,
//! idle close and draining shutdown.
use crate::prelude::*;

use std::{
    fs,
    io::{Seek, SeekFrom, Write},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use catalog::{
    AttentionState, FeedCursor, PageLimit, SessionAvailability, SessionErrorReason, SessionStatus,
};
use id_base::SessionId;
use session::SessionEvent;
use session_runtime::{DeltaMode, EventCursor, SubscribeRequest, SubscriptionItem};
use tokio::{
    sync::Semaphore,
    time::{Instant, sleep, timeout},
};
use work_queue::{Effects, InterruptReason, ItemState};

use super::fixtures::{
    Env, WAIT, add_profile, config, create, enqueue, hanging_round, held_text_round, register,
    shutdown, text_round, wait_for,
};
use crate::{MasterRuntime, SessionSubscription};

async fn wait_idle_after_turn(runtime: &MasterRuntime, session_id: SessionId) {
    wait_for("an idle session after a turn", || async {
        let entry = runtime.get_session(session_id).await.ok()?;
        let summary = &entry.parts().summary;
        (summary.status == SessionStatus::Idle && summary.indexed_through.get() > 2).then_some(())
    })
    .await;
}

async fn next(subscription: &mut SessionSubscription) -> SubscriptionItem {
    timeout(WAIT, subscription.next())
        .await
        .expect("item in time")
        .expect("subscription read")
        .expect("subscription open")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_runs_through_the_runtime_and_streams_to_a_subscriber() {
    // A completed block drops unread deltas, so the round stays open until they arrive.
    let release = Arc::new(Semaphore::new(0));
    let env = Env::new(vec![held_text_round("hello from the fake", &release)]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await;
    let session_id = create(&runtime, &project, Some(profile.parts().profile_id))
        .await
        .parts()
        .session_id;
    let mut feed = runtime.feed_watch();
    let request = SubscribeRequest {
        from: EventCursor {
            after_seq: 0,
            after_hash: None,
        },
        deltas: DeltaMode::On,
    };
    let mut subscription = runtime
        .subscribe(session_id, request)
        .await
        .expect("subscribe");
    let item = enqueue(&runtime, session_id, "hi").await;
    let (mut streamed, mut finished) = (String::new(), false);
    while !finished {
        match next(&mut subscription).await {
            SubscriptionItem::BlockDelta { text, .. } => {
                streamed.push_str(&text);
                if streamed == "hello from the fake" {
                    release.add_permits(1);
                }
            }
            SubscriptionItem::Events(records) => {
                for record in records {
                    let body = record.record().decode_body().expect("known kind");
                    let event = SessionEvent::try_from(body).expect("session event");
                    finished |= matches!(event, SessionEvent::TurnFinished(_));
                }
            }
            _ => {}
        }
    }
    assert_eq!(streamed, "hello from the fake", "deltas carry the text");
    assert!(matches!(
        env.item(session_id, item).await.state(),
        ItemState::Succeeded
    ));
    timeout(WAIT, feed.changed())
        .await
        .expect("feed woke")
        .expect("feed open");
    wait_idle_after_turn(&runtime, session_id).await;
    let limit = PageLimit::try_from(16_u16).expect("limit");
    let attention = runtime
        .attention_since(FeedCursor::MIN, limit)
        .await
        .expect("attention");
    let catalog::FeedRead::Changes(page) = attention else {
        panic!("a fresh feed needs no snapshot");
    };
    assert!(page.items.iter().any(|entry| entry.session_id == session_id
        && matches!(entry.kind, crate::AttentionKind::TurnFinished { .. })));
    drop(subscription);
    shutdown(runtime).await;
}

/// Breaks the `application_id` in the database header of a closed session.
fn corrupt(env: &Env, session_id: SessionId) {
    let dir = env.session_dir(session_id);
    for side in ["session.db-wal", "session.db-shm"] {
        let _absent = fs::remove_file(dir.join(side));
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(dir.join("session.db"))
        .expect("open database");
    file.seek(SeekFrom::Start(68)).expect("seek");
    file.write_all(&[0xde, 0xad, 0xbe, 0xef]).expect("write");
    file.sync_all().expect("sync");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_corrupt_session_is_unavailable_while_another_keeps_serving() {
    let env = Env::new(vec![text_round("ok")]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await.parts().profile_id;
    let broken = create(&runtime, &project, Some(profile))
        .await
        .parts()
        .session_id;
    let healthy = create(&runtime, &project, Some(profile))
        .await
        .parts()
        .session_id;
    shutdown(runtime).await;
    sleep(Duration::from_millis(100)).await;
    corrupt(&env, broken);
    let runtime = env.start().await;
    let error = runtime
        .enqueue(broken, super::fixtures::turn_request("hi"))
        .await
        .expect_err("corrupt session refused");
    assert_eq!(error.kind(), ErrorKind::SessionUnavailable);
    let entry = runtime.get_session(broken).await.expect("row kept");
    assert!(matches!(
        entry.parts().availability,
        SessionAvailability::Unavailable(_)
    ));
    enqueue(&runtime, healthy, "hi").await;
    wait_idle_after_turn(&runtime, healthy).await;
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_actor_restarts_with_backoff_and_finishes_the_turn() {
    let env = Env::new(vec![text_round("after restarts")]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await.parts().profile_id;
    let session_id = create(&runtime, &project, Some(profile))
        .await
        .parts()
        .session_id;
    env.factory.fail.store(2, Ordering::SeqCst);
    let started = Instant::now();
    let item = enqueue(&runtime, session_id, "hi").await;
    wait_for("the turn to complete", || async {
        let state = env.item(session_id, item).await.state().clone();
        matches!(state, ItemState::Succeeded).then_some(())
    })
    .await;
    assert!(
        started.elapsed() >= Duration::from_millis(150),
        "two backoffs waited"
    );
    assert_eq!(env.factory.builds.load(Ordering::SeqCst), 3);
    wait_for("availability restored", || async {
        let entry = runtime.get_session(session_id).await.ok()?;
        (entry.parts().availability == SessionAvailability::Ok).then_some(())
    })
    .await;
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_actor_failing_past_the_limit_stays_unavailable_until_reopened() {
    let env = Env::new(vec![text_round("finally")]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await.parts().profile_id;
    let session_id = create(&runtime, &project, Some(profile))
        .await
        .parts()
        .session_id;
    env.factory.fail.store(usize::MAX, Ordering::SeqCst);
    let item = enqueue(&runtime, session_id, "hi").await;
    wait_for("the restart limit", || async {
        (env.factory.builds.load(Ordering::SeqCst) >= 4).then_some(())
    })
    .await;
    wait_for("an unavailable session", || async {
        let error = runtime
            .enqueue(session_id, super::fixtures::turn_request("again"))
            .await
            .err()?;
        (error.kind() == ErrorKind::SessionUnavailable).then_some(())
    })
    .await;
    sleep(Duration::from_millis(300)).await;
    assert_eq!(
        env.factory.builds.load(Ordering::SeqCst),
        4,
        "no fifth attempt"
    );
    env.factory.fail.store(0, Ordering::SeqCst);
    runtime.reopen_session(session_id).await.expect("reopen");
    wait_for("the turn after reopen", || async {
        let state = env.item(session_id, item).await.state().clone();
        matches!(state, ItemState::Succeeded).then_some(())
    })
    .await;
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_interrupts_the_running_turn_and_joins_every_task() {
    let env = Env::new(vec![hanging_round()]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await.parts().profile_id;
    let session_id = create(&runtime, &project, Some(profile))
        .await
        .parts()
        .session_id;
    let item = enqueue(&runtime, session_id, "hang").await;
    wait_for("a running turn", || async {
        let state = env.item(session_id, item).await.state().clone();
        (state == ItemState::Running).then_some(())
    })
    .await;
    assert_eq!(runtime.open_actors().await.expect("count"), 1);
    shutdown(runtime).await;
    assert_eq!(
        env.item(session_id, item).await.state(),
        &ItemState::Interrupted {
            effects: Effects::None,
            reason: InterruptReason::Shutdown
        }
    );
    // The interrupted status is not idle, so the next start activates the session.
    let runtime = env.start().await;
    assert_eq!(runtime.open_actors().await.expect("count"), 1);
    shutdown(runtime).await;
    assert!(
        matches!(
            env.item(session_id, item).await.state(),
            ItemState::Interrupted { .. }
        ),
        "nothing is re-run"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn evicting_an_idle_actor_does_not_exceed_open_session_capacity() {
    let env = Env::new(Vec::new());
    let runtime = env
        .try_start(config(|parts| parts.max_open_sessions = 1))
        .await
        .expect("start");
    let project = register(&runtime, &env).await;
    let first = create(&runtime, &project, None).await.parts().session_id;
    let second = create(&runtime, &project, None).await.parts().session_id;

    assert_eq!(
        runtime
            .session_status(first)
            .await
            .expect("first status")
            .status,
        session::SessionStatus::Idle
    );
    assert_eq!(runtime.open_actors().await.expect("one actor"), 1);

    let error = runtime
        .session_status(second)
        .await
        .expect_err("capacity is enforced while eviction is in flight");
    assert_eq!(error.kind(), ErrorKind::Busy);
    assert_eq!(runtime.open_actors().await.expect("capacity count"), 1);

    wait_for("the evicted actor to close", || async {
        (runtime.open_actors().await.ok()? == 0).then_some(())
    })
    .await;
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_actor_closes_unless_a_subscription_holds_it() {
    let env = Env::new(vec![text_round("ok")]);
    let runtime = env
        .try_start(config(|parts| {
            parts.actor_idle_close = Duration::from_millis(100)
        }))
        .await
        .expect("start");
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await.parts().profile_id;
    let session_id = create(&runtime, &project, Some(profile))
        .await
        .parts()
        .session_id;
    enqueue(&runtime, session_id, "hi").await;
    wait_idle_after_turn(&runtime, session_id).await;
    wait_for("the idle actor to close", || async {
        (runtime.open_actors().await.ok()? == 0).then_some(())
    })
    .await;
    let request = SubscribeRequest {
        from: EventCursor {
            after_seq: 0,
            after_hash: None,
        },
        deltas: DeltaMode::Off,
    };
    let subscription = runtime
        .subscribe(session_id, request)
        .await
        .expect("subscribe");
    sleep(Duration::from_millis(400)).await;
    assert_eq!(runtime.open_actors().await.expect("count"), 1, "held open");
    drop(subscription);
    wait_for("the actor to close again", || async {
        (runtime.open_actors().await.ok()? == 0).then_some(())
    })
    .await;
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crashed_master_recovers_the_open_session_and_catches_up_the_index() {
    let env = Env::new(vec![hanging_round()]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await.parts().profile_id;
    let session_id = create(&runtime, &project, Some(profile))
        .await
        .parts()
        .session_id;
    let item = enqueue(&runtime, session_id, "hang").await;
    wait_for("a running turn", || async {
        let state = env.item(session_id, item).await.state().clone();
        (state == ItemState::Running).then_some(())
    })
    .await;
    // Dropping without shutdown aborts every task, as a crash would.
    drop(runtime);
    let runtime = wait_for("the lock to be released", || async {
        env.try_start(config(|_| {})).await.ok()
    })
    .await;
    wait_for("the index to catch up", || async {
        let entry = runtime.get_session(session_id).await.ok()?;
        (entry.parts().summary.status == SessionStatus::Error(SessionErrorReason::Interrupted))
            .then_some(())
    })
    .await;
    assert_eq!(
        env.item(session_id, item).await.state(),
        &ItemState::Interrupted {
            effects: Effects::None,
            reason: InterruptReason::Crash
        }
    );
    shutdown(runtime).await;
}
