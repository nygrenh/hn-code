use crate::prelude::*;

use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio::time::{sleep, timeout};

use super::{Events, Pacer, Published, SNAPSHOT_INTERVAL, Step};

/// Publishes `1..=BURST`, one every `GAP`.
const BURST: u64 = 100;
const GAP: Duration = Duration::from_millis(5);

impl Published for watch::Receiver<u64> {
    type State = u64;

    async fn changed(&mut self) -> bool {
        Self::changed(self).await.is_ok()
    }

    fn latest(&self) -> (u64, u64) {
        let version = *self.borrow();
        (version, version)
    }
}

/// An event naming the version published just before it, and whether it reads that state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Event {
    after: u64,
    reads: bool,
}

impl Events for mpsc::UnboundedReceiver<Event> {
    type Event = Event;

    async fn next(&mut self) -> Option<Event> {
        self.recv().await
    }
}

async fn drain(
    pacer: &mut Pacer<watch::Receiver<u64>, mpsc::UnboundedReceiver<Event>>,
) -> Vec<Step<u64, Event>> {
    let mut steps = Vec::new();
    loop {
        let step = timeout(Duration::from_secs(60), pacer.next())
            .await
            .expect("the pacer keeps going");
        if step == Step::Stopped {
            return steps;
        }
        steps.push(step);
    }
}

/// Publishes a burst with an event after each publish that `event` names, then stops.
async fn burst(event: impl Fn(u64) -> Option<Event> + Send + 'static) -> Vec<Step<u64, Event>> {
    let (state, states) = watch::channel(0);
    let (events, received) = mpsc::unbounded_channel();
    let publisher = tokio::spawn(async move {
        for version in 1..=BURST {
            sleep(GAP).await;
            state.send_replace(version);
            if let Some(event) = event(version) {
                events.send(event).expect("the pacer reads");
            }
        }
    });
    let mut pacer = Pacer::new(states, received, |event| event.reads);
    let steps = drain(&mut pacer).await;
    publisher.await.expect("publisher");
    steps
}

fn states(steps: &[Step<u64, Event>]) -> Vec<u64> {
    steps
        .iter()
        .filter_map(|step| match step {
            Step::State(version) => Some(*version),
            Step::Event(_) | Step::Stopped => None,
        })
        .collect()
}

/// The most states a burst may cost: one per interval it spans, and the first.
fn most() -> usize {
    let spanned = GAP * u32::try_from(BURST).expect("small");
    let intervals = spanned.as_millis().div_ceil(SNAPSHOT_INTERVAL.as_millis());
    usize::try_from(intervals).expect("small") + 1
}

#[tokio::test(start_paused = true)]
async fn a_burst_is_coalesced_and_its_last_state_arrives() {
    let sent = states(&burst(|_| None).await);
    assert!(sent.len() <= most(), "{sent:?}");
    assert!(sent.is_sorted_by(|a, b| a < b), "{sent:?}");
    assert_eq!(sent.first(), Some(&0));
    assert_eq!(sent.last(), Some(&BURST));
}

#[tokio::test(start_paused = true)]
async fn events_that_only_announce_change_all_pass_without_breaking_the_pace() {
    let steps = burst(|after| {
        Some(Event {
            after,
            reads: false,
        })
    })
    .await;
    let passed: Vec<u64> = steps
        .iter()
        .filter_map(|step| match step {
            Step::Event(event) => Some(event.after),
            Step::State(_) | Step::Stopped => None,
        })
        .collect();
    assert_eq!(passed, (1..=BURST).collect::<Vec<_>>());
    assert!(states(&steps).len() <= most());
}

#[tokio::test(start_paused = true)]
async fn an_event_that_reads_state_follows_the_state_it_was_published_after() {
    // Every seventh publish is followed by a reply, among events that only announce.
    let steps = burst(|after| {
        Some(Event {
            after,
            reads: after % 7 == 0,
        })
    })
    .await;
    let (mut seen, mut last, mut replies) = (0, 0, 0);
    for step in &steps {
        match step {
            Step::State(version) => seen = *version,
            Step::Event(event) => {
                assert_eq!(event.after, last + 1, "dropped or reordered");
                last = event.after;
                if event.reads {
                    assert!(seen >= event.after, "{event:?} overtook state {seen}");
                    replies += 1;
                }
            }
            Step::Stopped => {}
        }
    }
    assert_eq!((last, replies, seen), (BURST, BURST / 7, BURST));
}

#[tokio::test(start_paused = true)]
async fn events_queued_at_shutdown_still_arrive_after_the_final_state() {
    let (state, states) = watch::channel(0);
    let (events, received) = mpsc::unbounded_channel();
    let mut pacer = Pacer::new(states, received, |event: &Event| event.reads);
    assert_eq!(pacer.next().await, Step::State(0));
    let reply = Event {
        after: 1,
        reads: true,
    };
    state.send_replace(1);
    events.send(reply).expect("open");
    drop((state, events));
    assert_eq!(
        drain(&mut pacer).await,
        [Step::State(1), Step::Event(reply)]
    );
}
