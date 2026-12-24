//! The feed over scripted runtime events.
use crate::prelude::*;

use std::collections::VecDeque;

use iced::futures::StreamExt;

use super::*;

/// A runtime that published one empty snapshot.
struct Still;

impl Published for Still {
    type State = Arc<ClientSnapshot>;

    async fn changed(&mut self) -> bool {
        false
    }

    fn latest(&self) -> (u64, Self::State) {
        (0, Arc::default())
    }
}

struct Scripted(VecDeque<RuntimeEvent>);

impl Events for Scripted {
    type Event = RuntimeEvent;

    async fn next(&mut self) -> Option<RuntimeEvent> {
        self.0.pop_front()
    }
}

/// What the UI is sent for `events`, without the final stop.
pub(crate) async fn relayed(events: impl IntoIterator<Item = RuntimeEvent>) -> Vec<Message> {
    let (out, messages) = mpsc::channel(BUFFER);
    let events = Scripted(events.into_iter().collect());
    let pacer = Pacer::new(Still, events, only_announces);
    forward(pacer, Arc::default, out).await;
    let mut messages: Vec<_> = messages.collect().await;
    assert!(matches!(messages.pop(), Some(Message::RuntimeStopped)));
    messages
}

#[tokio::test]
async fn missed_events_are_announced_after_the_snapshot_that_replaces_them() {
    let messages = relayed([RuntimeEvent::Resync { missed: 3 }]).await;
    assert!(
        matches!(
            messages.as_slice(),
            [
                Message::Snapshot(_),
                Message::Snapshot(_),
                Message::EventsMissed
            ]
        ),
        "{messages:?}"
    );
}
