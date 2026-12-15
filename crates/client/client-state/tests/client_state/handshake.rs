//! Hello/Welcome/Reject, pairing, heartbeat and reconnect.

use std::time::Duration;

use hn_code_client_state::view::{
    ClientEvent, DeviceKind, Intent, MasterPhase, PairingSecret, PairingTicket,
};
use hn_code_client_state::{Effect, Input, TransportEvent};
use id_base::{DeviceId, InviteId, MasterId};
use protocol::{
    ClientBody, CodecName, ErrorDetail, Goodbye, GoodbyeReason, LimitsW, Paired, PairingCode, Pong,
    ProtocolRange, Reject, RejectCode, RejectReason, ServerBody, UnauthorizedReason, UnixMillis,
    WireCodec, WireError,
};

use crate::common::{
    Harness, MASTER_KEY, decoded, disconnected, events, master, paired_device, sends, welcome,
};

fn phase(harness: &Harness) -> MasterPhase {
    harness.state.connection(master()).unwrap().phase
}

fn reject(reason: RejectReason, retry_after_ms: Option<u32>) -> ServerBody {
    ServerBody::Reject(Reject {
        code: RejectCode::from(reason),
        message: String::from("no"),
        retry_after_ms,
        supported: Some(ProtocolRange { min: 11, max: 12 }),
        codecs: None,
        master_id: None,
    })
}

fn ticket() -> PairingTicket {
    PairingTicket {
        invite_id: InviteId::from_bytes([5; 16]),
        code: PairingSecret::from_bytes([6; 16]),
        device_name: String::from("laptop"),
        device_kind: DeviceKind::Cli,
    }
}

fn paired(master_id: MasterId) -> ServerBody {
    ServerBody::Paired(Paired {
        master_id,
        device_id: DeviceId::from_bytes([9; 32]),
        device_name: String::from("laptop"),
        capabilities: Vec::new(),
        limits: LimitsW::paired(WireCodec::Postcard, 45_000),
    })
}

/// Brings a new harness to the state just before `Welcome`.
fn negotiating(ticket: Option<PairingTicket>) -> Harness {
    let mut harness = Harness::new();
    harness.add_master(ticket);
    harness.transport(TransportEvent::Connected);
    harness.handshake(MASTER_KEY);
    harness
}

#[test]
fn hello_is_the_first_frame_and_names_the_pinned_master() {
    let mut harness = Harness::new();
    let effects = harness.add_master(None);
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Connect { .. }))
    );
    assert_eq!(phase(&harness), MasterPhase::Connecting);
    harness.transport(TransportEvent::Connected);
    assert_eq!(phase(&harness), MasterPhase::Handshaking);
    let effects = harness.handshake(MASTER_KEY);
    let frames = sends(&effects);
    let [frame] = frames.as_slice() else {
        panic!("one frame: {frames:?}");
    };
    let ClientBody::Hello(hello) = &frame.body else {
        panic!("hello: {frame:?}");
    };
    assert_eq!(frame.parts.corr.0, 0);
    assert_eq!(hello.master_id, master());
    assert_eq!(hello.protocol, ProtocolRange::V10);
    assert_eq!(hello.codecs[0], CodecName::from(WireCodec::Postcard));
    assert_eq!(phase(&harness), MasterPhase::Negotiating);
}

#[test]
fn welcome_for_a_paired_device_selects_the_codec_and_reaches_ready() {
    let mut harness = negotiating(None);
    let unnegotiated = harness.state.connection(master()).unwrap();
    assert_eq!(unnegotiated.max_blob_chunk, None, "no limit before Welcome");
    let effects = harness.notice(welcome(Some(paired_device())));
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::UseCodec {
            codec: WireCodec::Postcard,
            max_body: 65_495,
            ..
        }
    )));
    assert_eq!(phase(&harness), MasterPhase::Ready);
    let view = harness.state.connection(master()).unwrap();
    assert_eq!(view.device.unwrap().name, "laptop");
    assert_eq!(view.master_name.as_deref(), Some("test master"));
    assert!(view.capabilities.iter().any(|name| name == "deltas"));
    assert_eq!(
        view.max_blob_chunk,
        Some(protocol::LimitsW::paired(WireCodec::Postcard, 45_000).max_blob_chunk)
    );
    harness.transport(TransportEvent::Closed);
    let closed = harness.state.connection(master()).unwrap();
    assert_eq!(
        closed.max_blob_chunk, None,
        "a closed connection has no limit"
    );
    // Ready subscribes to the session list straight away.
    assert!(
        sends(&effects)
            .iter()
            .any(|frame| matches!(frame.body, ClientBody::SubscribeSessionList(_)))
    );
}

#[test]
fn wrong_peer_key_is_terminal_and_sends_no_hello() {
    let mut harness = Harness::new();
    harness.add_master(None);
    harness.transport(TransportEvent::Connected);
    let effects = harness.handshake([8; 32]);
    assert!(sends(&effects).is_empty());
    assert!(disconnected(&effects));
    assert_eq!(phase(&harness), MasterPhase::WrongMaster);
    assert!(harness.advance(Duration::from_secs(120)).is_empty());
}

#[test]
fn welcome_from_another_master_is_terminal() {
    let mut harness = negotiating(None);
    let ServerBody::Welcome(mut body) = welcome(Some(paired_device())) else {
        panic!("welcome");
    };
    body.master.id = MasterId::from_bytes([1; 32]);
    let effects = harness.notice(ServerBody::Welcome(body));
    assert!(disconnected(&effects));
    assert_eq!(phase(&harness), MasterPhase::WrongMaster);
}

#[test]
fn welcome_with_an_unoffered_codec_reconnects_after_a_backoff() {
    let mut harness = negotiating(None);
    let ServerBody::Welcome(mut body) = welcome(Some(paired_device())) else {
        panic!("welcome");
    };
    body.codec = CodecName::new("cbor");
    let effects = harness.notice(ServerBody::Welcome(body));
    assert!(disconnected(&effects));
    assert!(matches!(phase(&harness), MasterPhase::Backoff { .. }));
}

#[test]
fn frames_before_welcome_are_refused() {
    let mut harness = negotiating(None);
    let effects = harness.notice(ServerBody::Live(protocol::Live { next: 1 }));
    assert!(disconnected(&effects));
    assert!(matches!(phase(&harness), MasterPhase::Backoff { .. }));
}

#[test]
fn reject_table_sets_the_phase() {
    let mut harness = negotiating(None);
    harness.notice(reject(RejectReason::UnsupportedVersion, None));
    assert_eq!(
        phase(&harness),
        MasterPhase::VersionMismatch {
            min: Some(11),
            max: Some(12),
        }
    );

    let mut harness = negotiating(None);
    harness.notice(reject(RejectReason::Unauthorized, None));
    assert_eq!(phase(&harness), MasterPhase::Revoked);

    let mut harness = negotiating(None);
    harness.notice(reject(RejectReason::WrongMaster, None));
    assert_eq!(phase(&harness), MasterPhase::WrongMaster);

    let mut harness = negotiating(None);
    let at = harness.now;
    harness.notice(reject(RejectReason::Busy, Some(7_000)));
    assert_eq!(
        phase(&harness),
        MasterPhase::Backoff {
            until: at + Duration::from_secs(7),
        }
    );
}

#[test]
fn unpaired_without_an_invite_waits_and_does_not_retry() {
    let mut harness = negotiating(None);
    let effects = harness.notice(welcome(None));
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::PairingRequired { .. }))
    );
    assert_eq!(phase(&harness), MasterPhase::PairingRequired);
    // The master closes the idle unpaired connection; there is nothing to retry yet.
    harness.transport(TransportEvent::Closed);
    assert_eq!(phase(&harness), MasterPhase::PairingRequired);
    assert!(harness.advance(Duration::from_secs(600)).is_empty());
}

#[test]
fn pair_intent_after_pairing_required_reconnects_and_redeems_the_invite() {
    let mut harness = negotiating(None);
    harness.notice(welcome(None));
    harness.transport(TransportEvent::Closed);
    let (_, effects) = harness.intent(Intent::Pair {
        master: master(),
        ticket: ticket(),
    });
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Connect { .. }))
    );
    harness.transport(TransportEvent::Connected);
    harness.handshake(MASTER_KEY);
    let effects = harness.notice(welcome(None));
    assert_eq!(phase(&harness), MasterPhase::Pairing);
    let frames = sends(&effects);
    assert!(matches!(frames[0].body, ClientBody::Pair(_)));
}

#[test]
fn pairing_with_a_ticket_reaches_ready_and_reports_the_device() {
    let mut harness = negotiating(Some(ticket()));
    let effects = harness.notice(welcome(None));
    let frames = sends(&effects);
    let ClientBody::Pair(pair) = &frames[0].body else {
        panic!("pair");
    };
    assert_eq!(pair.code, PairingCode::from_bytes([6; 16]));
    let corr = frames[0].parts.corr;
    let effects = harness.reply(corr, paired(master()));
    assert!(events(&effects).iter().any(
        |event| matches!(event, ClientEvent::Paired { device_name, .. } if device_name == "laptop")
    ));
    assert_eq!(phase(&harness), MasterPhase::Ready);
}

#[test]
fn paired_naming_another_master_is_terminal() {
    let mut harness = negotiating(Some(ticket()));
    let effects = harness.notice(welcome(None));
    let corr = sends(&effects)[0].parts.corr;
    let effects = harness.reply(corr, paired(MasterId::from_bytes([1; 32])));
    assert!(disconnected(&effects));
    assert_eq!(phase(&harness), MasterPhase::WrongMaster);
}

#[test]
fn refused_invite_is_dropped_and_reported() {
    let mut harness = negotiating(Some(ticket()));
    let effects = harness.notice(welcome(None));
    let corr = sends(&effects)[0].parts.corr;
    let detail = ErrorDetail::Unauthorized {
        reason: UnauthorizedReason::PAIRING_REJECTED,
    };
    let error = WireError::new(&detail, "pairing rejected", None).unwrap();
    let effects = harness.reply(corr, ServerBody::WireError(error));
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::PairingFailed { .. }))
    );
    assert_eq!(phase(&harness), MasterPhase::PairingRequired);
}

#[test]
fn inputs_of_an_old_connection_are_ignored() {
    let mut harness = Harness::ready();
    let old = harness.conn();
    harness.transport(TransportEvent::Closed);
    harness.advance(Duration::from_secs(60));
    assert_ne!(harness.conn(), old);
    assert_eq!(phase(&harness), MasterPhase::Connecting);
    harness.input(Input::Transport {
        master: master(),
        conn: old,
        event: TransportEvent::Closed,
    });
    let effects = harness.input(Input::Frame {
        master: master(),
        conn: old,
        frame: Box::new(decoded(
            0,
            0,
            protocol::FrameFlags::empty(),
            welcome(Some(paired_device())),
        )),
    });
    assert_eq!(phase(&harness), MasterPhase::Connecting);
    assert!(effects.is_empty());
}

#[test]
fn heartbeat_pings_at_a_third_of_idle_and_needs_no_request() {
    let mut harness = Harness::ready();
    let effects = harness.advance(Duration::from_secs(15));
    let frames = sends(&effects);
    let ping = frames
        .iter()
        .find(|frame| matches!(frame.body, ClientBody::Ping(_)))
        .expect("a ping is due");
    let corr = ping.parts.corr;
    let effects = harness.reply(
        corr,
        ServerBody::Pong(Pong {
            nonce: 1,
            server_time_ms: UnixMillis(0),
        }),
    );
    assert!(
        events(&effects)
            .iter()
            .all(|event| !matches!(event, ClientEvent::Protocol { .. }))
    );
}

#[test]
fn idle_connection_with_pongs_survives_many_idle_windows() {
    let mut harness = Harness::ready();
    for _ in 0..20 {
        let effects = harness.advance(Duration::from_secs(15));
        assert!(!disconnected(&effects));
        for frame in sends(&effects) {
            if matches!(frame.body, ClientBody::Ping(_)) {
                harness.reply(
                    frame.parts.corr,
                    ServerBody::Pong(Pong {
                        nonce: 0,
                        server_time_ms: UnixMillis(0),
                    }),
                );
            }
        }
    }
    assert_eq!(phase(&harness), MasterPhase::Ready);
}

#[test]
fn silence_past_the_idle_window_closes_and_reconnects() {
    let mut harness = Harness::ready();
    let effects = harness.advance(Duration::from_secs(46));
    assert!(disconnected(&effects));
    assert!(matches!(phase(&harness), MasterPhase::Backoff { .. }));
}

#[test]
fn reconnect_backoff_grows_and_stays_within_bounds() {
    let mut harness = Harness::ready();
    harness.transport(TransportEvent::Closed);
    let mut delays = Vec::new();
    for _ in 0..12 {
        let MasterPhase::Backoff { until } = phase(&harness) else {
            panic!("backoff");
        };
        delays.push(until.duration_since(harness.now));
        harness.now = until;
        let effects = harness.input(hn_code_client_state::Input::Tick);
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::Connect { .. }))
        );
        harness.transport(TransportEvent::Failed);
    }
    assert!(delays.iter().all(|delay| *delay <= Duration::from_secs(30)));
    assert!(delays[0] >= Duration::from_millis(250));
    assert!(delays[11] >= Duration::from_secs(15));
}

#[test]
fn connect_stalled_past_its_deadline_fails_over_to_backoff() {
    let mut harness = Harness::new();
    harness.add_master(None);
    let effects = harness.advance(Duration::from_secs(11));
    assert!(disconnected(&effects));
    assert!(matches!(phase(&harness), MasterPhase::Backoff { .. }));
}

#[test]
fn goodbye_revoked_is_terminal_and_other_reasons_retry() {
    let mut harness = Harness::ready();
    harness.notice(ServerBody::Goodbye(Goodbye {
        reason: GoodbyeReason::REVOKED,
        message: String::new(),
        retry_after_ms: None,
    }));
    assert_eq!(phase(&harness), MasterPhase::Revoked);

    let mut harness = Harness::ready();
    let at = harness.now;
    harness.notice(ServerBody::Goodbye(Goodbye {
        reason: GoodbyeReason::SHUTDOWN,
        message: String::new(),
        retry_after_ms: Some(3_000),
    }));
    assert_eq!(
        phase(&harness),
        MasterPhase::Backoff {
            until: at + Duration::from_secs(3),
        }
    );
}

#[test]
fn disconnect_intent_says_goodbye_and_stops_retrying() {
    let mut harness = Harness::ready();
    let (_, effects) = harness.intent(Intent::Disconnect(master()));
    assert!(
        sends(&effects)
            .iter()
            .any(|frame| matches!(frame.body, ClientBody::Goodbye(_)))
    );
    assert!(disconnected(&effects));
    assert_eq!(phase(&harness), MasterPhase::Disconnected);
    assert!(harness.advance(Duration::from_secs(600)).is_empty());
}

#[test]
fn deadlines_are_asked_for_with_a_wake() {
    let mut harness = Harness::new();
    let effects = harness.add_master(None);
    let wake = effects.iter().find_map(|effect| match effect {
        Effect::Wake(at) => Some(*at),
        _ => None,
    });
    assert_eq!(wake, Some(harness.now + Duration::from_secs(10)));
}

#[test]
fn version_skew_names_the_older_side() {
    use hn_code_client_state::view::VersionSkew;
    let ours = protocol::PROTOCOL_VERSION;
    let skew = |min, max| MasterPhase::VersionMismatch { min, max }.version_skew();
    assert_eq!(
        skew(Some(ours + 1), Some(ours + 2)),
        Some(VersionSkew::AppOlder)
    );
    assert_eq!(
        skew(Some(ours - 2), Some(ours - 1)),
        Some(VersionSkew::MasterOlder)
    );
    assert_eq!(skew(None, None), Some(VersionSkew::Unknown));
    assert_eq!(MasterPhase::Ready.version_skew(), None);

    let mut harness = negotiating(None);
    harness.notice(reject(RejectReason::UnsupportedVersion, None));
    assert_eq!(phase(&harness).version_skew(), Some(VersionSkew::AppOlder));
}
