//! Compile-time contracts of the port and the domain types that cross tasks.
use std::sync::Arc;

use hn_code_catalog::{
    AttentionEntry, Device, Error, ErrorKind, FeedChange, FeedRead, IdempotencyRecord, IndexUpdate,
    Invite, InviteCode, InviteCodeHash, MasterMetadata, MasterStore, ModelProfile, Project,
    RedeemOutcome, SessionIndexEntry, Tombstone,
};

const fn assert_send_sync<T: Send + Sync>() {}

const _: () = {
    assert_send_sync::<Box<dyn MasterStore>>();
    assert_send_sync::<Arc<dyn MasterStore>>();
    assert_send_sync::<Error>();
    assert_send_sync::<ErrorKind>();
    assert_send_sync::<AttentionEntry>();
    assert_send_sync::<Device>();
    assert_send_sync::<FeedChange>();
    assert_send_sync::<FeedRead<FeedChange>>();
    assert_send_sync::<IdempotencyRecord>();
    assert_send_sync::<IndexUpdate>();
    assert_send_sync::<Invite>();
    assert_send_sync::<InviteCode>();
    assert_send_sync::<InviteCodeHash>();
    assert_send_sync::<MasterMetadata>();
    assert_send_sync::<ModelProfile>();
    assert_send_sync::<Project>();
    assert_send_sync::<RedeemOutcome>();
    assert_send_sync::<SessionIndexEntry>();
    assert_send_sync::<Tombstone>();
};

// Port futures are `BoxFuture`, so they are `Send` and can cross a spawn boundary.
fn assert_send_future<F: Future + Send>(future: F) -> F {
    future
}

#[expect(dead_code, reason = "this only has to compile")]
async fn port_is_usable_through_a_trait_object_across_await(store: Arc<dyn MasterStore>) {
    let load = assert_send_future(store.load_master());
    let _loaded = load.await;
    let boot = assert_send_future(store.begin_boot());
    let _epoch = boot.await;
}

#[test]
fn port_is_object_safe() {
    let store: Option<Arc<dyn MasterStore>> = None;
    assert!(store.is_none());
}
