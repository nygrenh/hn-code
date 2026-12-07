use std::collections::BTreeSet;

use hn_code_protocol::*;

use crate::bodies::client_bodies;
use crate::server_bodies::server_bodies;

#[test]
fn kind_codes_and_names_are_unique() {
    let codes: BTreeSet<u16> = KINDS.iter().map(|info| info.kind.get()).collect();
    let names: BTreeSet<&str> = KINDS.iter().map(|info| info.name).collect();
    assert_eq!(codes.len(), KINDS.len());
    assert_eq!(names.len(), KINDS.len());
}

#[test]
fn kind_table_is_in_code_order_and_avoids_invalid_and_reserved_codes() {
    assert!(KINDS.windows(2).all(|pair| pair[0].kind < pair[1].kind));
    for info in KINDS {
        assert_ne!(info.kind.get(), 0x0000);
        assert_ne!(info.kind.get(), 0xFFFF);
        assert!(
            info.kind.get() < 0x0B00,
            "{} is in a future range",
            info.name
        );
        assert!(
            !RESERVED_KINDS.contains(&info.kind),
            "{} is reserved",
            info.name
        );
    }
    assert!(RESERVED_KINDS.iter().all(|kind| kind.info().is_none()));
}

#[test]
fn every_request_names_one_response_kind_in_the_opposite_direction() {
    for info in KINDS {
        match info.class {
            KindClass::Request | KindClass::Bootstrap if info.kind == Kind::HELLO => {
                assert_eq!(info.response, Some(Kind::WELCOME));
            }
            KindClass::Request => {
                assert_eq!(
                    info.direction,
                    KindDirection::ClientToServer,
                    "{}",
                    info.name
                );
                let response = info
                    .response
                    .and_then(Kind::info)
                    .unwrap_or_else(|| panic!("{} has no response", info.name));
                assert_eq!(response.class, KindClass::Response, "{}", info.name);
                assert_eq!(response.direction, KindDirection::ServerToClient);
            }
            _ => assert_eq!(
                info.response, None,
                "{} must not name a response",
                info.name
            ),
        }
    }
}

#[test]
fn every_response_kind_answers_some_request() {
    for info in KINDS
        .iter()
        .filter(|info| info.class == KindClass::Response)
    {
        assert!(
            KINDS
                .iter()
                .any(|request| request.response == Some(info.kind)),
            "{} answers nothing",
            info.name
        );
    }
}

#[test]
fn every_kind_has_exactly_one_body_type_per_direction() {
    let client: Vec<Kind> = client_bodies().iter().map(ClientBody::kind).collect();
    let server: Vec<Kind> = server_bodies().iter().map(ServerBody::kind).collect();
    let client_set: BTreeSet<Kind> = client.iter().copied().collect();
    let server_set: BTreeSet<Kind> = server.iter().copied().collect();
    assert_eq!(client_set.len(), client.len(), "duplicate client body");
    assert_eq!(server_set.len(), server.len(), "duplicate server body");
    for info in KINDS {
        assert_eq!(
            client_set.contains(&info.kind),
            info.direction.allows(Direction::ClientToServer),
            "client body coverage of {}",
            info.name
        );
        assert_eq!(
            server_set.contains(&info.kind),
            info.direction.allows(Direction::ServerToClient),
            "server body coverage of {}",
            info.name
        );
    }
}

#[test]
fn kind_display_names_known_and_unknown_codes() {
    assert_eq!(Kind::ENQUEUE_TURN.to_string(), "EnqueueTurn");
    assert_eq!(Kind::new(0x7ABC).to_string(), "unknown (0x7abc)");
    assert_eq!(format!("{:?}", Kind::ERROR), "Kind(0x00ff Error)");
}
