//! The archive gate: refused while work remains, then every work command is refused.
use crate::prelude::*;

use session::SessionStatus;
use tokio::time::timeout;
use work_queue::{EditCommand, ItemState, RetryCommand, Title};

use super::{
    edits::{blocked, stop_running, try_edit},
    fixtures::{
        Harness, WAIT, config, device, enqueue, hanging_round, idempotency_key, text_round,
        turn_command,
    },
};
use crate::{EnqueueRequest, ErrorKind, RetryRequest, SessionHandle, SetTitleRequest};

pub(super) async fn archive(handle: &SessionHandle) -> Result<(), Error> {
    timeout(WAIT, handle.archive())
        .await
        .expect("archive in time")
}

#[tokio::test(flavor = "multi_thread")]
async fn archive_with_a_queued_item_is_session_busy_and_leaves_the_gate_open() {
    let scripts = vec![hanging_round(&["held"]), text_round("reply")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let (handle, _running, items) = blocked(&mut harness, ["queued"]).await;
    let error = archive(&handle).await.expect_err("busy");
    assert_eq!(
        error.kind(),
        ErrorKind::SessionBusy {
            status: SessionStatus::Running
        }
    );
    stop_running(&handle).await;
    harness.wait_item(items[0], ItemState::is_terminal).await;
    archive(&handle).await.expect("idle now");
}

#[tokio::test(flavor = "multi_thread")]
async fn work_on_an_archived_session_is_refused_until_it_is_unarchived() {
    let mut harness = Harness::new(vec![text_round("reply")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let done = enqueue(&handle, "before").await;
    harness.wait_item(done, ItemState::is_terminal).await;
    archive(&handle).await.expect("archive");
    archive(&handle).await.expect("idempotent");

    let enqueue_error = handle
        .enqueue(EnqueueRequest {
            command: turn_command("after"),
            by: device(),
            key: idempotency_key(),
            uploads: Vec::new(),
        })
        .await
        .expect_err("archived");
    let retry_error = handle
        .retry(RetryRequest {
            command: RetryCommand {
                item: done,
                overrides: None,
            },
            by: device(),
            key: idempotency_key(),
        })
        .await
        .expect_err("archived");
    let edit_error = try_edit(
        &handle,
        EditCommand::Cancel {
            item: done,
            expected: None,
        },
        idempotency_key(),
    )
    .await
    .expect_err("archived");
    let title_error = handle
        .set_title(SetTitleRequest {
            title: Title::new("renamed").expect("title"),
            by: device(),
            key: idempotency_key(),
        })
        .await
        .expect_err("archived");
    for error in [enqueue_error, retry_error, edit_error, title_error] {
        assert_eq!(error.kind(), ErrorKind::Archived);
    }
    // Reads stay available.
    assert_eq!(
        timeout(WAIT, handle.work_item(done))
            .await
            .expect("in time")
            .expect("read")
            .state(),
        &ItemState::Succeeded
    );

    timeout(WAIT, handle.unarchive())
        .await
        .expect("in time")
        .expect("unarchive");
    let after = enqueue(&handle, "after").await;
    harness.wait_item(after, ItemState::is_terminal).await;
}
