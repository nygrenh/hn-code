//! Who keeps the slots, and what is left of them after an interrupted take.
use crate::prelude::*;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use agent::{
    Hold, ScriptWork,
    re_exports::{BoxFuture, CancellationToken},
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{Instant, advance, timeout},
};

use super::{Clock, Parking};

const SOON: Duration = Duration::from_secs(1);

/// One slot of a line that has room for one.
struct Slot {
    line: Arc<Semaphore>,
    held: Mutex<Option<OwnedSemaphorePermit>>,
}

impl Slot {
    fn held() -> Arc<Self> {
        let line = Arc::new(Semaphore::new(1));
        let permit = Arc::clone(&line).try_acquire_owned().expect("free");
        Arc::new(Self {
            line,
            held: Mutex::new(Some(permit)),
        })
    }

    fn is_held(&self) -> bool {
        self.held.lock().expect("lock").is_some()
    }

    fn occupy(&self) -> OwnedSemaphorePermit {
        Arc::clone(&self.line).try_acquire_owned().expect("free")
    }
}

impl Hold for Slot {
    fn give_back(&self) {
        *self.held.lock().expect("lock") = None;
    }

    fn take(&self) -> BoxFuture<'_, Result<(), agent::Error>> {
        Box::pin(async move {
            if !self.is_held() {
                let permit = Arc::clone(&self.line).acquire_owned().await.expect("open");
                *self.held.lock().expect("lock") = Some(permit);
            }
            Ok(())
        })
    }
}

#[tokio::test(start_paused = true)]
async fn slots_are_given_back_only_when_nothing_works_and_something_waits() {
    let (turn, helper) = (Slot::held(), Slot::held());
    let held = || (turn.is_held(), helper.is_held());
    let clock = Clock::new(Instant::now() + SOON);
    let cut = CancellationToken::new();
    let parking = Parking::new(&*turn, &clock, &cut);
    let script = parking.work();
    script.hold(Arc::clone(&helper) as _);
    let (asking, running) = (parking.work(), parking.work());
    script.rest();
    asking.wait();
    assert_eq!(held(), (true, true), "a call still runs");
    drop(running);
    assert_eq!(held(), (false, false), "all that is left waits");
    asking.go_on().await.expect("taken");
    assert_eq!(held(), (true, true));
    drop(asking);
    assert_eq!(held(), (true, true), "the script goes on next");
    script.resume().await.expect("held");
    assert_eq!(held(), (true, true));
}

#[tokio::test(start_paused = true)]
async fn two_answers_at_once_take_the_slots_once() {
    let turn = Slot::held();
    let clock = Clock::new(Instant::now() + SOON);
    let cut = CancellationToken::new();
    let parking = Parking::new(&*turn, &clock, &cut);
    let (first, second) = (parking.work(), parking.work());
    first.wait();
    second.wait();
    let both = async { tokio::join!(first.go_on(), second.go_on()) };
    let (first, second) = timeout(SOON, both).await.expect("no deadlock");
    first.and(second).expect("taken");
    assert!(turn.is_held());
}

#[tokio::test(start_paused = true)]
async fn an_interrupted_take_keeps_nothing_and_waiting_costs_no_budget() {
    let (turn, helper) = (Slot::held(), Slot::held());
    let deadline = Instant::now() + SOON;
    let clock = Clock::new(deadline);
    let cut = CancellationToken::new();
    let parking = Parking::new(&*turn, &clock, &cut);
    let script = parking.work();
    script.hold(Arc::clone(&helper) as _);
    script.rest();
    let (asking, other) = (parking.work(), parking.work());
    asking.wait();
    other.wait();
    let busy = helper.occupy();
    // The turn's own slot is free, the helper's is not.
    timeout(SOON * 5, asking.go_on())
        .await
        .expect_err("the helper line is taken");
    assert!(turn.is_held());
    drop(asking);
    assert!(!turn.is_held(), "the other call still waits");
    let taken = async {
        advance(SOON * 5).await;
        drop(busy);
    };
    let (gone_on, ()) = tokio::join!(other.go_on(), taken);
    gone_on.expect("taken");
    assert!(turn.is_held() && helper.is_held());
    let (moved, paused) = clock.finish();
    assert_eq!((moved - deadline, paused), (SOON * 10, SOON * 10));
}

#[tokio::test(start_paused = true)]
async fn a_script_that_is_cut_off_leaves_the_line_at_once() {
    let turn = Slot::held();
    let clock = Clock::new(Instant::now() + SOON);
    let cut = CancellationToken::new();
    let parking = Parking::new(&*turn, &clock, &cut);
    let (script, asking) = (parking.work(), parking.work());
    script.rest();
    asking.wait();
    let _busy = turn.occupy();
    let since = Instant::now();
    let (resumed, ()) = tokio::join!(script.resume(), async { cut.cancel() });
    assert_eq!(
        resumed.expect_err("cut off").kind(),
        agent::ErrorKind::Cancelled
    );
    assert_eq!(since.elapsed(), Duration::ZERO);
}
