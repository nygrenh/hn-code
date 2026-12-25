//! Waiting at the queues with a paused clock.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::Duration;

use catalog::{ModelServerSettings, QueueOrder, RequestsAtOnce, Revision};
use id_base::SessionId;
use session_runtime::{ModelPurpose, ResourcePermit};
use tokio::{sync::mpsc, time::timeout};

use super::*;

const LOCAL: &str = "http://localhost:8080/v1";

fn request(url: &str, session: u8, purpose: ModelPurpose) -> ModelRequest {
    let server = ServerAddress::of_url(url).expect("address");
    ModelRequest::of_session(server, SessionId::from_bytes([session; 16]), purpose)
}

fn turn(scheduler: &ModelScheduler, session: u8) -> Box<dyn ModelPlace> {
    scheduler.place(request(LOCAL, session, ModelPurpose::Turn))
}

/// Takes a slot that must be free.
async fn take(place: &dyn ModelPlace) -> ResourcePermit {
    let none = |ahead| panic!("{ahead} ahead");
    timeout(Duration::ZERO, place.acquire(&none))
        .await
        .expect("a free slot")
        .expect("open")
}

/// Whether `place` gets no slot now.
async fn is_full(place: &dyn ModelPlace) -> bool {
    let quiet = |_ahead| {};
    timeout(Duration::ZERO, place.acquire(&quiet))
        .await
        .is_err()
}

/// The slot of a turn that goes on, with its place.
type Held = (ResourcePermit, Box<dyn ModelPlace>);
type Waiting = tokio::task::JoinHandle<Result<Held, session_runtime::ErrorKind>>;

/// Waits in a task; the receiver hears how many are ahead.
fn wait(place: Box<dyn ModelPlace>) -> (Waiting, mpsc::UnboundedReceiver<u32>) {
    let (sender, ahead) = mpsc::unbounded_channel();
    let waiting = tokio::spawn(async move {
        let report = |before| sender.send(before).expect("the test listens");
        match place.acquire(&report).await {
            Ok(permit) => Ok((permit, place)),
            Err(error) => Err(error.kind().clone()),
        }
    });
    (waiting, ahead)
}

fn settings(limit: Option<u16>, revision: i64) -> ModelServer {
    let address = ServerAddress::of_url(LOCAL).expect("address");
    ModelServer {
        settings: ModelServerSettings {
            requests_at_once: limit.map(|limit| RequestsAtOnce::try_from(limit).expect("limit")),
            order: QueueOrder::ToEnd,
            ..ModelServerSettings::for_address(&address)
        },
        address,
        revision: Revision::try_from(revision).expect("revision"),
    }
}

#[tokio::test(start_paused = true)]
async fn two_spellings_of_one_address_share_one_slot() {
    let scheduler = ModelScheduler::default();
    let first = scheduler.place(request(LOCAL, 1, ModelPurpose::Turn));
    let second = scheduler.place(request("http://127.0.0.1:8080", 2, ModelPurpose::Title));
    let other = scheduler.place(request("http://localhost:9090", 3, ModelPurpose::Turn));
    let _held = take(&*first).await;
    assert!(is_full(&*second).await);
    let _other = take(&*other).await;
}

#[tokio::test(start_paused = true)]
async fn a_hosted_service_has_no_limit_until_someone_sets_one() {
    let scheduler = ModelScheduler::default();
    let mut held = Vec::new();
    for session in 0..32 {
        let request = request("https://api.example.com", session, ModelPurpose::Turn);
        let place = scheduler.place(request);
        held.push((take(&*place).await, place));
    }
}

#[tokio::test(start_paused = true)]
async fn waiters_hear_live_how_many_are_ahead() {
    let scheduler = ModelScheduler::default();
    let first = turn(&scheduler, 1);
    let held = take(&*first).await;
    let (second, mut second_ahead) = wait(turn(&scheduler, 2));
    assert_eq!(second_ahead.recv().await, Some(1));
    let (third, mut third_ahead) = wait(turn(&scheduler, 3));
    assert_eq!(third_ahead.recv().await, Some(2));
    // The second is stopped: its place is free at once.
    second.abort();
    assert!(second.await.err().is_some_and(|error| error.is_cancelled()));
    assert_eq!(third_ahead.recv().await, Some(1));
    drop(held);
    drop(first);
    let _third = third.await.expect("joined").expect("granted");
    assert_eq!(third_ahead.recv().await, None);
}

#[tokio::test(start_paused = true)]
async fn a_kept_slot_is_lent_after_its_time_and_not_before() {
    let scheduler = ModelScheduler::default();
    let first = turn(&scheduler, 1);
    drop(take(&*first).await);
    let started = Instant::now();
    let (second, _ahead) = wait(turn(&scheduler, 2));
    let _lent = second.await.expect("joined").expect("granted");
    assert_eq!(started.elapsed(), Duration::from_secs(10));
}

#[tokio::test(start_paused = true)]
async fn a_wait_for_something_else_frees_the_kept_slot_at_once() {
    let scheduler = ModelScheduler::default();
    let first = turn(&scheduler, 1);
    drop(take(&*first).await);
    let second = turn(&scheduler, 2);
    assert!(is_full(&*second).await);
    first.give_up();
    let _permit = take(&*second).await;
}

#[tokio::test(start_paused = true)]
async fn a_slot_granted_to_a_waiter_that_left_goes_to_the_next() {
    let scheduler = ModelScheduler::default();
    let first = turn(&scheduler, 1);
    let held = take(&*first).await;
    let second = turn(&scheduler, 2);
    let quiet = |_ahead| {};
    let mut waits = second.acquire(&quiet);
    timeout(Duration::ZERO, &mut waits).await.expect_err("full");
    // Granted now, but the waiter is dropped before it looks.
    drop(held);
    drop(first);
    drop(waits);
    let third = turn(&scheduler, 3);
    drop(second);
    let _permit = take(&*third).await;
}

#[tokio::test(start_paused = true)]
async fn a_changed_limit_wakes_those_it_lets_in() {
    let scheduler = ModelScheduler::default();
    let first = turn(&scheduler, 1);
    let _held = take(&*first).await;
    let (second, mut second_ahead) = wait(turn(&scheduler, 2));
    let (third, mut third_ahead) = wait(turn(&scheduler, 3));
    assert_eq!(second_ahead.recv().await, Some(1));
    assert_eq!(third_ahead.recv().await, Some(2));
    scheduler.configure(&settings(Some(2), 2));
    let _second = second.await.expect("joined").expect("granted");
    assert_eq!(third_ahead.recv().await, Some(1));
    scheduler.configure(&settings(None, 3));
    let _third = third.await.expect("joined").expect("granted");
}

#[tokio::test(start_paused = true)]
async fn closing_refuses_waiters_and_later_requests_and_keeps_running_ones() {
    let scheduler = ModelScheduler::default();
    let first = turn(&scheduler, 1);
    let held = take(&*first).await;
    let (second, mut ahead) = wait(turn(&scheduler, 2));
    assert_eq!(ahead.recv().await, Some(1));
    scheduler.close();
    let refused = second.await.expect("joined").err();
    assert_eq!(refused, Some(session_runtime::ErrorKind::Port));
    drop(held);
    let quiet = |_ahead| {};
    for url in [LOCAL, "http://localhost:9090"] {
        let place = scheduler.place(request(url, 3, ModelPurpose::Turn));
        assert!(place.acquire(&quiet).await.is_err(), "{url}");
    }
}

#[tokio::test(start_paused = true)]
async fn many_sessions_all_get_their_turn_in_order() {
    let scheduler = Arc::new(ModelScheduler::default());
    let order = Arc::new(Mutex::new(Vec::new()));
    let first = turn(&scheduler, 0);
    let held = take(&*first).await;
    let mut turns = Vec::new();
    for session in 1..20 {
        let (place, order) = (turn(&scheduler, session), Arc::clone(&order));
        let (joined, joins) = tokio::sync::oneshot::channel();
        turns.push(tokio::spawn(async move {
            let joined = Mutex::new(Some(joined));
            let report = |_ahead| {
                if let Some(joined) = joined.lock().expect("lock").take() {
                    joined.send(()).expect("the test listens");
                }
            };
            for step in 0..3 {
                let permit = place.acquire(&report).await.expect("granted");
                order.lock().expect("lock").push((session, step));
                tokio::time::sleep(Duration::from_secs(5)).await;
                drop(permit);
                // A short tool.
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }));
        joins.await.expect("waits");
    }
    drop(held);
    drop(first);
    for turn in turns {
        turn.await.expect("turn");
    }
    let expected: Vec<_> = (1..20)
        .flat_map(|session| (0..3).map(move |step| (session, step)))
        .collect();
    assert_eq!(*order.lock().expect("lock"), expected);
}
