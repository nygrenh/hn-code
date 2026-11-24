//! Open blocks beyond the in-memory buffer: spilled to a spool so an aborted turn keeps
//! the whole partial text.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use base::BoxFuture;
use session::{
    SessionEvent,
    re_exports::{Content, StopScope},
};
use tokio::{
    sync::Notify,
    time::{Instant, sleep, timeout},
};
use work_queue::{ItemState, StateKind};

use super::fixtures::{
    FsSpools, Harness, Step, WAIT, config, delta, device, enqueue, events, idempotency_key, start,
    subscribe, wait_delta_text,
};
use crate::{
    DeltaMode, SessionBlobs, SessionHandle, SessionSpool, SessionSpools, SpoolKey, StopRequest,
    actor::Faults,
};

/// 104 KiB in 8 KiB parts, each part its own letter so order is checked.
fn long_text() -> (Vec<String>, String) {
    let parts: Vec<String> = (b'a'..=b'm')
        .map(|letter| char::from(letter).to_string().repeat(8 * 1024))
        .collect();
    let whole = parts.concat();
    (parts, whole)
}

fn hanging(parts: &[String]) -> Vec<Step> {
    let mut steps = vec![start()];
    steps.extend(parts.iter().map(|part| delta(part)));
    steps.push(Step::Hang);
    steps
}

/// Stops the running turn and lets the drain timeout abort the child.
async fn stop_and_abort(
    harness: &Harness,
    handle: &SessionHandle,
    item: session::re_exports::ItemId,
) {
    let request = StopRequest {
        scope: StopScope::RunningTurn,
        by: device(),
        key: idempotency_key(),
    };
    timeout(WAIT, handle.stop(request))
        .await
        .expect("stop in time")
        .expect("stop accepted");
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state().kind(), StateKind::Stopped);
}

async fn spool_keys(harness: &Harness) -> Vec<SpoolKey> {
    FsSpools(harness.blob_store()).keys().await.expect("keys")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_aborted_block_beyond_the_buffer_keeps_its_whole_text_from_the_spill() {
    let (parts, whole) = long_text();
    let mut harness = Harness::new(vec![hanging(&parts)], config(|_| {})).await;
    let faults = Faults {
        hang_after_turn: true,
        ..Faults::default()
    };
    let (handle, _exit) = harness.start_with(faults).await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    let item = enqueue(&handle, "go").await;
    wait_delta_text(&mut live, &whole).await;
    let deadline = Instant::now() + WAIT;
    while spool_keys(&harness).await.is_empty() {
        assert!(Instant::now() < deadline, "the block never spilled");
        sleep(Duration::from_millis(20)).await;
    }
    stop_and_abort(&harness, &handle, item).await;
    let events = events(&handle).await;
    let blob = events
        .iter()
        .find_map(|event| match event {
            SessionEvent::BlockCompleted(block) if block.partial => match &block.content {
                Content::Blob { blob, .. } => Some(blob.clone()),
                Content::Inline(_) => None,
            },
            _ => None,
        })
        .expect("the partial block was kept as a blob");
    let bytes = harness
        .ports()
        .blobs
        .read_prefix(&blob, usize::MAX)
        .await
        .expect("read")
        .expect("readable");
    assert!(
        bytes == whole.as_bytes(),
        "the partial text is whole and in order"
    );
    assert!(
        spool_keys(&harness).await.is_empty(),
        "the spill is removed"
    );
}

/// Spools that cannot be opened; `tried` fires on the first attempt.
struct BrokenSpools {
    tried: Arc<Notify>,
}

impl SessionSpools for BrokenSpools {
    fn open(&self, _key: SpoolKey) -> BoxFuture<'_, Result<Arc<dyn SessionSpool>, Error>> {
        self.tried.notify_one();
        Box::pin(async { Err(session_runtime_err!(Blob, "disk full")) })
    }

    fn keys(&self) -> BoxFuture<'_, Result<Vec<SpoolKey>, Error>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_spill_aborts_the_block_without_text_and_the_turn_still_stops() {
    let (parts, whole) = long_text();
    let mut harness = Harness::new(vec![hanging(&parts)], config(|_| {})).await;
    let tried = Arc::new(Notify::new());
    harness.spools = Some(Arc::new(BrokenSpools {
        tried: Arc::clone(&tried),
    }));
    let faults = Faults {
        hang_after_turn: true,
        ..Faults::default()
    };
    let (handle, _exit) = harness.start_with(faults).await;
    let mut live = subscribe(&handle, 0, None, DeltaMode::On).await;
    let item = enqueue(&handle, "go").await;
    wait_delta_text(&mut live, &whole).await;
    timeout(WAIT, tried.notified())
        .await
        .expect("the actor tried to spill");
    stop_and_abort(&harness, &handle, item).await;
    let events = events(&handle).await;
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::BlockAborted(_)))
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, SessionEvent::BlockCompleted(_))),
        "a truncated prefix is never committed as the block"
    );
    assert!(harness.resources.all_released());
}
