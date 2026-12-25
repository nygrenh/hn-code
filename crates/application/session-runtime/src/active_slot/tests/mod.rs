#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::Duration;

use base::BoxFuture;
use tokio::{sync::Semaphore, time::timeout};

use super::*;
use crate::{ModelPlace, ModelRequest};

/// Lets a person work at once, and everyone else when `others` allows it.
struct PersonsFirst {
    others: Arc<Semaphore>,
}

impl MasterResources for PersonsFirst {
    fn work_permit(&self, asker: Asker) -> BoxFuture<'_, Result<ResourcePermit, Error>> {
        Box::pin(async move {
            if asker.origin == WorkOrigin::Person {
                return Ok(ResourcePermit::new(()));
            }
            let permit = Arc::clone(&self.others).acquire_owned().await;
            permit
                .map(ResourcePermit::new)
                .map_err(|source| session_runtime_err!(Port, "closed", source))
        })
    }

    fn model_place(&self, _request: ModelRequest) -> Box<dyn ModelPlace> {
        panic!("nothing here asks a model")
    }
}

fn slot(others: &Arc<Semaphore>) -> ActiveSlot {
    let resources = PersonsFirst {
        others: Arc::clone(others),
    };
    ActiveSlot::new(Arc::new(resources), SessionId::from_bytes([1; 16]))
}

#[tokio::test]
async fn a_message_does_not_wait_behind_the_title_of_its_session() {
    let others = Arc::new(Semaphore::new(0));
    let slot = slot(&others);
    let mut title = Box::pin(slot.share(WorkOrigin::Nobody));
    let waits = timeout(Duration::ZERO, &mut title).await;
    waits.expect_err("the title waits");
    let person = timeout(Duration::ZERO, slot.share(WorkOrigin::Person)).await;
    let person = person.expect("at once").expect("open");
    let shared = timeout(Duration::ZERO, title).await;
    shared.expect("the title shares the permit").expect("open");
    drop(person);
}

#[tokio::test]
async fn whoever_missed_the_permit_still_stands_in_line() {
    let others = Arc::new(Semaphore::new(0));
    let slot = slot(&others);
    let mut title = Box::pin(slot.share(WorkOrigin::Nobody));
    let waits = timeout(Duration::ZERO, &mut title).await;
    waits.expect_err("the title waits");
    // The person's work is over before the title looks.
    drop(slot.share(WorkOrigin::Person).await.expect("open"));
    let waits = timeout(Duration::ZERO, &mut title).await;
    waits.expect_err("nothing is held any more");
    others.add_permits(1);
    let own = timeout(Duration::ZERO, title).await;
    own.expect("its own turn came").expect("open");
    assert_eq!(others.available_permits(), 1);
}
