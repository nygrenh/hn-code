//! Invite URI and flag parsing, with errors that never show the code.
use crate::prelude::*;

use client_runtime::MasterKey;

use crate::invite::InviteInput;

const KEY: &str = "0202020202020202020202020202020202020202020202020202020202020202";
const INVITE: &str = "00000000-0000-4000-8000-0000000000aa";
const CODE: &str = "c0dec0dec0dec0dec0dec0dec0dec0de";

fn uri(extra: &str) -> String {
    format!("tau://pair?key={KEY}&invite={INVITE}&code={CODE}{extra}")
}

#[test]
fn uri_with_every_parameter_parses() {
    let master = MasterKey::from_bytes([2; 32]).master_id();
    let text = uri(&format!(
        "&endpoint=ws%3A%2F%2F10.0.0.2%3A7777&endpoint=wss://tau.example/ws&label=home+box&master={master}&future=1"
    ));
    let input = InviteInput::from_uri(&text).unwrap();
    assert_eq!(input.key, MasterKey::from_bytes([2; 32]));
    assert_eq!(input.invite_id.to_string(), INVITE);
    assert_eq!(
        input.endpoints,
        ["ws://10.0.0.2:7777", "wss://tau.example/ws"]
    );
    assert_eq!(input.label.as_deref(), Some("home box"));
    let invite = input.into_invite(None, String::from("laptop"));
    assert_eq!(invite.label, "home box");
    assert_eq!(invite.ticket.device_name, "laptop");
}

#[test]
fn malformed_uris_are_usage_errors_naming_the_problem() {
    let cases = [
        (String::from("https://pair?x=1"), "tau://pair"),
        (
            format!("tau://pair?invite={INVITE}&code={CODE}&endpoint=ws://a"),
            "no key",
        ),
        (
            format!("tau://pair?key={KEY}&code={CODE}&endpoint=ws://a"),
            "no invite",
        ),
        (
            format!("tau://pair?key={KEY}&invite={INVITE}&endpoint=ws://a"),
            "no code",
        ),
        (uri(""), "no endpoint"),
        (
            uri(
                "&endpoint=ws://a&master=0303030303030303030303030303030303030303030303030303030303030303",
            ),
            "does not match",
        ),
        (uri("&endpoint=%zz"), "percent-encoding"),
        (
            format!("tau://pair?key=xyz&invite={INVITE}&code={CODE}&endpoint=ws://a"),
            "64 hex",
        ),
        (
            format!("tau://pair?key={KEY}&invite={INVITE}&code=1234&endpoint=ws://a"),
            "32 hex",
        ),
    ];
    for (text, expected) in cases {
        let error = InviteInput::from_uri(&text).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Usage, "{text}");
        assert!(
            error.message().contains(expected),
            "{text}: {}",
            error.message()
        );
        assert!(!error.message().contains(CODE), "{text}");
    }
}

#[test]
fn flags_and_a_typed_code_build_an_invite() {
    let input = InviteInput::from_parts(
        KEY,
        INVITE.parse().unwrap(),
        vec![String::from("ws://127.0.0.1:1")],
        "C0DEC0DE-C0DEC0DE C0DEC0DE-C0DEC0DE",
    )
    .unwrap();
    let from_uri = InviteInput::from_uri(&uri("&endpoint=ws://127.0.0.1:1")).unwrap();
    assert_eq!(input, from_uri);
    let error =
        InviteInput::from_parts(KEY, INVITE.parse().unwrap(), Vec::new(), CODE).unwrap_err();
    assert!(error.message().contains("no endpoint"));
}
