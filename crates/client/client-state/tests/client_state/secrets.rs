//! Secrets never reach `Debug`, on any path through the core.

use hn_code_client_state::view::{
    DeviceKind, Intent, IntentFailure, IntentReply, IntentStatus, Mutation, MutationKind,
    NotFoundEntity as NotFoundView, PairingSecret, PairingTicket, ProfileParams, ProviderView,
    RpcFailureDetail, SecretBytes,
};
use hn_code_client_state::{
    CacheMode, ClientConfig, Effect, Input, OutboxDurability, StoreWrite, TransportEvent,
};
use id_base::{InviteId, ProfileId};
use protocol::{
    ClientBody, ErrorDetail, HasSecret, NotFoundEntity, ProfileInfo, ProfileParamsW,
    ProfileUpdated, ProviderKindCode, Replayed, ServerBody, UnixMillis, WireActor,
};

use crate::common::{Harness, MASTER_KEY, master, sends, statuses, welcome};
use crate::fixtures::{request, rpc_error};

const PROFILE: ProfileId = ProfileId::from_bytes([6; 16]);

const API_KEY: &[u8] = b"sk-very-secret-api-key";
const CODE: [u8; 16] = [0xAB; 16];

/// No textual form of the key or code: as text, decimal or hex bytes.
fn assert_clean(text: &str) {
    assert!(!text.contains("sk-very-secret"), "{text}");
    let decimal = API_KEY
        .iter()
        .take(4)
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    assert!(!text.contains(&decimal), "{text}");
    assert!(!text.to_lowercase().contains("abababab"), "{text}");
    assert!(!text.contains("171, 171"), "{text}");
}

fn add_profile() -> Intent {
    Intent::Mutate(Mutation::AddProfile {
        master: master(),
        name: String::from("p"),
        provider: ProviderView::OpenAi,
        model: String::from("m"),
        base_url: None,
        params: ProfileParams::default(),
        secret: Some(SecretBytes::new(API_KEY.to_vec())),
    })
}

fn ticket() -> PairingTicket {
    PairingTicket {
        invite_id: InviteId::from_bytes([5; 16]),
        code: PairingSecret::from_bytes(CODE),
        device_name: String::from("laptop"),
        device_kind: DeviceKind::Cli,
    }
}

#[test]
fn api_key_is_absent_from_the_debug_of_every_stage() {
    assert_clean(&format!("{:?}", SecretBytes::new(API_KEY.to_vec())));
    let intent = add_profile();
    assert_clean(&format!("{intent:?}"));
    assert_clean(&format!(
        "{:?}",
        Input::Intent(hn_code_client_state::view::IntentId::new(1), add_profile())
    ));

    let mut harness = Harness::ready();
    let (_, effects) = harness.intent(add_profile());
    assert_clean(&format!("{effects:?}"));
    assert_clean(&format!("{:?}", harness.state));
    assert_clean(&format!("{:?}", harness.state.outbox(master())));
}

#[test]
fn api_key_still_reaches_the_wire_and_each_send_is_complete() {
    let mut harness = Harness::ready();
    let (_, effects) = harness.intent(add_profile());
    let frames = sends(&effects);
    let protocol::ClientBody::AddProfile(body) = &frames[0].body else {
        panic!("add profile");
    };
    assert_eq!(body.secret.as_ref().unwrap().expose(), API_KEY);
}

#[test]
fn pairing_code_is_absent_from_debug_but_reaches_the_wire() {
    assert_clean(&format!("{:?}", ticket()));
    assert_clean(&format!(
        "{:?}",
        Intent::Pair {
            master: master(),
            ticket: ticket(),
        }
    ));
    let mut harness = Harness::new();
    harness.add_master(Some(ticket()));
    harness.transport(hn_code_client_state::TransportEvent::Connected);
    harness.handshake(MASTER_KEY);
    let effects: Vec<Effect> = harness.notice(welcome(None));
    assert_clean(&format!("{effects:?}"));
    let frames = sends(&effects);
    let protocol::ClientBody::Pair(pair) = &frames[0].body else {
        panic!("pair");
    };
    assert_eq!(pair.code.expose(), &CODE);
}

#[test]
fn only_changes_holding_a_secret_are_marked_unpersistable() {
    let Intent::Mutate(with_secret) = add_profile() else {
        panic!("mutation");
    };
    assert!(with_secret.carries_secret());
    let without = Mutation::RenameSession {
        session: crate::common::qsession(),
        title: String::from("t"),
    };
    assert!(!without.carries_secret());
}

fn set_secret(secret: &[u8]) -> Mutation {
    Mutation::SetProfileSecret {
        master: master(),
        profile: PROFILE,
        secret: SecretBytes::new(secret.to_vec()),
    }
}

fn durable_ready() -> Harness {
    let mut harness = Harness::with_config(ClientConfig {
        outbox: OutboxDurability::Durable,
        cache: CacheMode::On,
        ..ClientConfig::default()
    });
    harness.add_master(None);
    harness.connect_ready();
    harness
}

fn profile_info() -> ProfileInfo {
    ProfileInfo {
        profile_id: PROFILE,
        name: String::from("p"),
        provider_kind: ProviderKindCode::OPENAI,
        model: String::from("m"),
        base_url: None,
        server: hn_code_client_state::re_exports::ServerAddress::of_url("http://localhost:1")
            .expect("server"),
        params: ProfileParamsW::default(),
        openrouter: None,
        has_secret: HasSecret::Yes,
        used_by_sessions: 0,
        revision: 2,
        updated_by: WireActor::Master,
        updated_at_ms: UnixMillis(1),
        ext: Vec::new(),
    }
}

#[test]
fn replaced_api_key_is_absent_from_debug_and_never_stored() {
    let mutation = set_secret(API_KEY);
    assert!(mutation.carries_secret());
    assert_eq!(mutation.kind(), MutationKind::SetProfileSecret);
    assert_eq!((mutation.master(), mutation.session()), (master(), None));
    assert_clean(&format!("{mutation:?}"));
    assert_clean(&format!(
        "{:?}",
        Input::Intent(
            hn_code_client_state::view::IntentId::new(1),
            Intent::Mutate(set_secret(API_KEY))
        )
    ));
    let mut harness = durable_ready();
    let (id, effects) = harness.intent(Intent::Mutate(set_secret(API_KEY)));
    assert_clean(&format!("{effects:?}"));
    assert_clean(&format!("{:?}", harness.state));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Persist(StoreWrite::PutIntent { .. }))),
        "never written to the device store"
    );
    assert!(statuses(&effects, id).is_empty(), "not queued");
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn replaced_api_key_reaches_the_wire_and_the_reply_is_the_profile() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Mutate(set_secret(API_KEY)));
    let (corr, body) = request(&effects, |body| {
        matches!(body, ClientBody::SetProfileSecret(_))
    });
    let ClientBody::SetProfileSecret(sent) = body else {
        panic!("set profile secret");
    };
    assert_eq!(sent.profile_id, PROFILE);
    assert_eq!(sent.secret.expose(), API_KEY);
    let effects = harness.reply(
        corr,
        ServerBody::ProfileUpdated(ProfileUpdated {
            profile: profile_info(),
            replayed: Replayed::No,
        }),
    );
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(IntentReply::Profile(view, _))]
            if view.has_secret && *view.id.id() == PROFILE
    ));
}

#[test]
fn replacing_the_key_of_an_unknown_profile_is_rejected_and_not_resent() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Mutate(set_secret(API_KEY)));
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::SetProfileSecret(_))
    });
    let effects = harness.reply(
        corr,
        rpc_error(&ErrorDetail::NotFound {
            entity: NotFoundEntity::PROFILE,
        }),
    );
    let [IntentStatus::Failed(IntentFailure::Rejected(failure))] =
        statuses(&effects, id).as_slice()
    else {
        panic!("a rejection");
    };
    assert_eq!(
        failure.detail,
        RpcFailureDetail::NotFound(NotFoundView::Profile)
    );
    let effects = harness.transport(TransportEvent::Closed);
    assert!(statuses(&effects, id).is_empty());
    let effects = harness.connect_ready();
    assert!(
        crate::fixtures::requests(&effects)
            .iter()
            .all(|(_, body)| !matches!(body, ClientBody::SetProfileSecret(_)))
    );
}

#[test]
fn an_empty_key_or_no_connection_fails_without_sending() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Mutate(set_secret(b"")));
    assert!(sends(&effects).is_empty());
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Failed(IntentFailure::InvalidRequest { field })] if field == "secret"
    ));

    let mut offline = Harness::new();
    offline.add_master(None);
    let (id, effects) = offline.intent(Intent::Mutate(set_secret(API_KEY)));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::NotConnected)]
    );
}
