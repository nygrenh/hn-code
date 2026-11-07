//! Secrets never reach `Debug`, on any path through the core.

use id_base::InviteId;
use tau_client_state::view::{
    DeviceKind, Intent, Mutation, PairingSecret, PairingTicket, ProfileParams, SecretBytes,
};
use tau_client_state::{Effect, Input};

use crate::common::{Harness, MASTER_KEY, master, sends, welcome};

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
        provider_kind: String::from("openai"),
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
        Input::Intent(tau_client_state::view::IntentId::new(1), add_profile())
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
    harness.transport(tau_client_state::TransportEvent::Connected);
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
