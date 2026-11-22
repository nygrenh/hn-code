use client_state::view::OutboxState;
use client_state::{ErrorKind, MAX_OUTBOX_PAYLOAD_BYTES, OUTBOX_OWNER_STALE_AFTER, OutboxStore};
use id_base::MasterId;

use crate::support::{Fixture, at, intent, is_conflict, kind_of, owner};

const STALE_MS: i64 = 60_000;

#[test]
fn the_stale_threshold_is_sixty_seconds() {
    assert_eq!(OUTBOX_OWNER_STALE_AFTER.as_millis(), 60_000);
}

#[test]
fn entries_pass_to_another_runtime_only_after_the_owner_heartbeat_is_stale() {
    let fixture = Fixture::new();
    let gui = fixture.second();
    let master = fixture.master(1);
    let cli = &fixture.cache;
    cli.put_intent(owner(1), &intent(master, 1), at(0))
        .expect("cli queues");

    let early = gui
        .claim_intents(owner(2), master, at(STALE_MS))
        .expect("claim at exactly 60 s");
    assert!(early.is_empty(), "a 60 s old heartbeat still holds");
    assert_eq!(
        cli.claim_intents(owner(1), master, at(STALE_MS))
            .expect("owner still holds")
            .len(),
        1
    );

    let taken = gui
        .claim_intents(owner(2), master, at(2 * STALE_MS + 1))
        .expect("claim after the heartbeat went stale");
    assert_eq!(taken, vec![intent(master, 1)]);
    assert!(is_conflict(cli.remove_intent(
        owner(1),
        master,
        intent(master, 1).idempotency_key
    )));
    assert!(is_conflict(cli.put_intent(
        owner(1),
        &intent(master, 1),
        at(2 * STALE_MS + 2)
    )));
    gui.remove_intent(owner(2), master, intent(master, 1).idempotency_key)
        .expect("new owner finishes it");
}

#[test]
fn heartbeats_keep_ownership() {
    let fixture = Fixture::new();
    let master = fixture.master(1);
    let cache = &fixture.cache;
    cache
        .put_intent(owner(1), &intent(master, 1), at(0))
        .expect("queue");
    cache.heartbeat(owner(1), at(45_000)).expect("heartbeat");
    cache
        .heartbeat(owner(1), at(10))
        .expect("an older heartbeat changes nothing");
    assert!(
        cache
            .claim_intents(owner(2), master, at(45_000 + STALE_MS))
            .expect("claim")
            .is_empty()
    );
    assert_eq!(
        cache
            .claim_intents(owner(2), master, at(45_001 + STALE_MS))
            .expect("claim")
            .len(),
        1
    );
}

#[test]
fn claim_returns_entries_in_intent_order_with_their_state() {
    let fixture = Fixture::new();
    let master = fixture.master(1);
    let cache = &fixture.cache;
    for n in [3, 1, 2] {
        cache
            .put_intent(owner(1), &intent(master, n), at(0))
            .expect("queue");
    }
    let mut sent = intent(master, 1);
    sent.state = OutboxState::Sent;
    sent.attempts = 2;
    cache.put_intent(owner(1), &sent, at(1)).expect("update");
    let claimed = cache.claim_intents(owner(1), master, at(2)).expect("claim");
    assert_eq!(claimed, vec![intent(master, 3), sent, intent(master, 2)]);
}

#[test]
fn bounds_and_registration_are_checked() {
    let fixture = Fixture::new();
    let master = fixture.master(1);
    let mut big = intent(master, 1);
    big.payload = vec![0; MAX_OUTBOX_PAYLOAD_BYTES + 1];
    assert_eq!(
        kind_of(fixture.cache.put_intent(owner(1), &big, at(0))),
        ErrorKind::Invalid { field: "payload" }
    );
    let unknown = MasterId::from_bytes([7; 32]);
    assert!(is_conflict(fixture.cache.put_intent(
        owner(1),
        &intent(unknown, 1),
        at(0)
    )));
    fixture
        .cache
        .remove_intent(owner(1), master, intent(master, 9).idempotency_key)
        .expect("absent entry");
}

#[test]
fn debug_output_omits_the_payload() {
    let master = MasterId::from_bytes([1; 32]);
    let mut stored = intent(master, 1);
    stored.payload = b"do-not-print".to_vec();
    let debug = format!("{stored:?}");
    assert!(!debug.contains("do-not-print"));
    assert!(debug.contains("len"));
}
