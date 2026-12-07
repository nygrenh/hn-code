use crate::prelude::*;

#[test]
fn raw_message_has_an_opaque_owned_boundary() {
    let message = RawMessage::from_bytes(b"hn-code");
    assert_eq!(message.as_bytes(), b"hn-code");
    assert_eq!(message.len(), 7);
    assert!(!message.is_empty());
    assert_eq!(message.into_vec(), b"hn-code");
}

#[test]
fn default_config_is_one_secure_channel_data_frame() {
    assert_eq!(MAX_MESSAGE_SIZE, 65_539);
    assert_eq!(
        TransportConfig::default().max_message_size(),
        MAX_MESSAGE_SIZE
    );
}

#[test]
fn config_rejects_zero_and_values_above_the_bound() {
    assert!(matches!(
        TransportConfig::new(0).unwrap_err().kind(),
        ConfigErrorKind::InvalidMaxMessageSize { requested: 0 }
    ));
    assert!(matches!(
        TransportConfig::new(MAX_MESSAGE_SIZE + 1)
            .unwrap_err()
            .kind(),
        ConfigErrorKind::InvalidMaxMessageSize { .. }
    ));
    assert_eq!(TransportConfig::new(1024).unwrap().max_message_size(), 1024);
}

#[test]
fn first_close_cause_wins_and_is_shared_across_clones() {
    let state = ConnectionState::new();
    let other = state.clone();
    assert_eq!(state.cause(), None);
    other.close(CloseCause::PeerClosed);
    state.close(CloseCause::Failed);
    assert_eq!(state.cause(), Some(CloseCause::PeerClosed));
    assert!(other.is_closed());
}

#[test]
fn dropped_guard_marks_failed_and_completed_guard_does_not() {
    let state = ConnectionState::new();
    TerminalGuard::new(&state).complete();
    assert!(!state.is_closed());
    drop(TerminalGuard::new(&state));
    assert_eq!(state.cause(), Some(CloseCause::Failed));
}

#[test]
fn transport_base_types_are_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<RawMessage>();
    assert_send_sync::<ConnectionState>();
    assert_send_sync::<TransportConfig>();
}
