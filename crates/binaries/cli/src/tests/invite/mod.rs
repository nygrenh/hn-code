//! The CLI's invite input over the shared parser: usage errors, the flag
//! form and the label override. Parser cases live in client-state.
use crate::prelude::*;

use client_runtime::MasterKey;

use crate::invite::{from_parts, from_uri, into_invite};

const KEY: &str = "0202020202020202020202020202020202020202020202020202020202020202";
const INVITE: &str = "00000000-0000-4000-8000-0000000000aa";
const CODE: &str = "c0dec0dec0dec0dec0dec0dec0dec0de";

fn uri(extra: &str) -> String {
    format!("hn-code://pair?key={KEY}&invite={INVITE}&code={CODE}{extra}")
}

#[test]
fn the_invite_label_or_the_override_or_the_short_id_names_the_master() {
    let master = MasterKey::from_bytes([2; 32]).master_id();
    let labelled = from_uri(&uri("&endpoint=ws%3A%2F%2F10.0.0.2%3A7777&label=home+box")).unwrap();
    let invite = into_invite(&labelled, None, String::from("laptop"));
    assert_eq!(invite.master_key, MasterKey::from_bytes([2; 32]));
    assert_eq!(invite.endpoints, ["ws://10.0.0.2:7777"]);
    assert_eq!(invite.label, "home box");
    assert_eq!(invite.ticket.device_name, "laptop");
    let renamed = into_invite(
        &labelled,
        Some(String::from("work")),
        String::from("laptop"),
    );
    assert_eq!(renamed.label, "work", "--label wins");
    let bare = from_uri(&uri("&endpoint=ws://a")).unwrap();
    let invite = into_invite(&bare, None, String::from("laptop"));
    assert_eq!(invite.label, master.to_short_string());
}

#[test]
fn malformed_uris_are_usage_errors_naming_the_problem_without_the_code() {
    let cases = [
        (String::from("https://pair?x=1"), "hn-code://pair"),
        (uri(""), "no endpoint"),
        (
            format!("hn-code://pair?key={KEY}&invite={INVITE}&code=1234&endpoint=ws://a"),
            "32 hex",
        ),
        (uri(&format!("&endpoint=ws://a&code={CODE}")), "repeats"),
    ];
    for (text, expected) in cases {
        let error = from_uri(&text).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Usage, "{text}");
        assert!(
            error.message().contains(expected),
            "{text}: {}",
            error.message()
        );
        assert!(!format!("{error:?}").contains(CODE), "{text}");
    }
}

#[test]
fn flags_and_a_typed_code_build_the_same_invite_as_the_uri() {
    let endpoints = [String::from("ws://127.0.0.1:1/x?y=1&z")];
    let parts = from_parts(
        KEY,
        INVITE.parse().unwrap(),
        &endpoints,
        "C0DEC0DE-C0DEC0DE C0DEC0DE-C0DEC0DE",
    )
    .unwrap();
    let parsed = from_uri(&uri("&endpoint=ws%3A%2F%2F127.0.0.1%3A1%2Fx%3Fy%3D1%26z")).unwrap();
    assert_eq!(parts, parsed);
    let error = from_parts(KEY, INVITE.parse().unwrap(), &[], CODE).unwrap_err();
    assert!(error.message().contains("no endpoint"), "{error:?}");
}

#[test]
fn a_flag_value_cannot_inject_a_parameter() {
    let endpoints = [String::from("ws://a")];
    let injected = format!("{CODE}&endpoint=ws://evil");
    let error = from_parts(KEY, INVITE.parse().unwrap(), &endpoints, &injected).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Usage);
    assert!(error.message().contains("32 hex"), "{error:?}");
    let error = from_parts("xyz", INVITE.parse().unwrap(), &endpoints, CODE).unwrap_err();
    assert!(error.message().contains("64 hex"), "{error:?}");
}
