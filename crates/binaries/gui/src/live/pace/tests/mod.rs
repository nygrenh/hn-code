use crate::prelude::*;

use std::time::Duration;

use client_runtime::RuntimeEvent;
use client_state::re_exports::{BlockId, MasterId, SessionId, TurnId};
use client_state::view::{AttentionChange, ClientEvent, Q, SessionChange};
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep, timeout};

use crate::live::feed::only_announces;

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

/// An event naming the version published just before it, and whether the UI acts on it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Event {
    after: u64,
    shown: bool,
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
    let mut pacer = Pacer::new(states, received, |event| !event.shown);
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
async fn an_event_follows_the_state_it_was_published_after() {
    // Every seventh publish is followed by a reply, among ignored events.
    let steps = burst(|after| {
        Some(Event {
            after,
            shown: after % 7 == 0,
        })
    })
    .await;
    let (mut seen, mut replies) = (0, Vec::new());
    for step in &steps {
        match step {
            Step::State(version) => seen = *version,
            Step::Event(event) => {
                assert!(seen >= event.after, "{event:?} overtook state {seen}");
                replies.push(event.after);
            }
            Step::Stopped => {}
        }
    }
    let every: Vec<u64> = (1..=BURST).filter(|after| after % 7 == 0).collect();
    assert_eq!((replies, seen), (every, BURST), "dropped or reordered");
}

impl Events for mpsc::UnboundedReceiver<RuntimeEvent> {
    type Event = RuntimeEvent;

    async fn next(&mut self) -> Option<RuntimeEvent> {
        self.recv().await
    }
}

/// What the runtime announces as a delta lands.
fn announcements(delta: u64) -> [ClientEvent; 4] {
    let master = MasterId::from_bytes([1; 32]);
    let session = Q::new(master, SessionId::from_bytes([2; 16]));
    let change = SessionChange::BlockDelta {
        turn: TurnId::from_bytes([3; 16]),
        block: BlockId::from_bytes([4; 16]),
        delta_seq: u32::try_from(delta).expect("small"),
        text: "more".into(),
    };
    [
        ClientEvent::Session { session, change },
        ClientEvent::SessionListChanged { master },
        ClientEvent::Attention {
            master,
            change: AttentionChange::Replaced,
        },
        ClientEvent::QueueChanged { session },
    ]
}

#[tokio::test(start_paused = true)]
async fn a_burst_of_streamed_deltas_costs_one_message_per_interval() {
    let (state, states) = watch::channel(0);
    let (events, received) = mpsc::unbounded_channel();
    let publisher = tokio::spawn(async move {
        for delta in 1..=BURST {
            sleep(GAP).await;
            for event in announcements(delta) {
                events
                    .send(RuntimeEvent::Client(event))
                    .expect("the pacer reads");
            }
            state.send_replace(delta);
        }
    });
    let mut pacer = Pacer::new(states, received, only_announces);
    let mut sent = Vec::new();
    loop {
        match timeout(Duration::from_secs(60), pacer.next())
            .await
            .expect("the pacer keeps going")
        {
            Step::State(version) => sent.push(version),
            Step::Event(event) => panic!("a message for {event:?}"),
            Step::Stopped => break,
        }
    }
    publisher.await.expect("publisher");
    assert!(sent.len() <= most(), "{sent:?}");
    assert_eq!(sent.last(), Some(&BURST));
}

#[tokio::test(start_paused = true)]
async fn events_queued_at_shutdown_still_arrive_after_the_final_state() {
    let (state, states) = watch::channel(0);
    let (events, received) = mpsc::unbounded_channel();
    let mut pacer = Pacer::new(states, received, |event: &Event| !event.shown);
    assert_eq!(pacer.next().await, Step::State(0));
    let reply = Event {
        after: 1,
        shown: true,
    };
    state.send_replace(1);
    events.send(reply).expect("open");
    drop((state, events));
    assert_eq!(
        drain(&mut pacer).await,
        [Step::State(1), Step::Event(reply)]
    );
}
