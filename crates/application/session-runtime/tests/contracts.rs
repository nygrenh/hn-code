//! Compile-time contracts of the public cross-task API.
use hn_code_session_runtime::{
    IndexWatch, SessionActor, SessionHandle, StatusWatch, Subscription, SubscriptionItem,
};

const fn assert_send_sync<T: Send + Sync>() {}
const fn assert_send<T: Send>() {}
const fn assert_clone<T: Clone>() {}

fn run_is_send(actor: SessionActor) -> impl Send {
    actor.run()
}

#[test]
fn handle_and_watches_are_send_sync_and_cheap_to_clone() {
    assert_send_sync::<SessionHandle>();
    assert_send_sync::<StatusWatch>();
    assert_send_sync::<IndexWatch>();
    assert_clone::<SessionHandle>();
}

#[test]
fn actor_run_and_subscription_move_into_owned_tasks() {
    assert_send::<SessionActor>();
    assert_send::<Subscription>();
    assert_send::<SubscriptionItem>();
    let _run: fn(SessionActor) -> _ = run_is_send;
}
