//! The shared `hn-code://pair?…` invite parser.

use hn_code_client_state::ErrorKind;
use hn_code_client_state::view::{DeviceKind, InviteParts, MAX_INVITE_ENDPOINTS, PairingSecret};
use id_base::{InviteId, MasterId};

const KEY: [u8; 32] = [7; 32];
const INVITE: &str = "0123abcd-4567-49ef-8123-456789abcdef";
const CODE: &str = "00112233445566778899aabbccddeeff";
/// [`CODE`] one byte short.
const SHORT_CODE: &str = "00112233445566778899aabbccddee";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn link(extra: &str) -> String {
    format!(
        "hn-code://pair?key={}&invite={INVITE}&code={CODE}&endpoint=tcp%3A%2F%2F10.0.0.1%3A7700{extra}",
        hex(&KEY)
    )
}

fn field_of(uri: &str) -> &'static str {
    let error = InviteParts::parse(uri).unwrap_err();
    let ErrorKind::Invalid { field } = error.kind() else {
        panic!("invalid, got {error:?}");
    };
    assert!(
        !error.to_string().contains(CODE) && !format!("{error:?}").contains(CODE),
        "{error:?}"
    );
    field
}

#[test]
fn a_full_link_parses_with_its_key_master_endpoints_and_label() {
    let master = MasterId::from_static_pub(&KEY);
    let uri = link(&format!(
        "&endpoint=tcp%3A%2F%2Fhost%3A1&label=my+laptop&master={master}&future=1"
    ));
    let parts = InviteParts::parse(&format!("  {uri}\n")).unwrap();
    assert_eq!(parts.master_key(), &KEY);
    assert_eq!(parts.master(), master);
    assert_eq!(parts.invite_id(), INVITE.parse::<InviteId>().unwrap());
    assert_eq!(
        parts.endpoints(),
        ["tcp://10.0.0.1:7700", "tcp://host:1"].map(String::from)
    );
    assert_eq!(parts.label(), Some("my laptop"));
    let ticket = parts.ticket(String::from("desk"), DeviceKind::Gui);
    assert_eq!(ticket.invite_id, parts.invite_id());
    assert_eq!(
        ticket.code,
        PairingSecret::from_bytes([
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff
        ])
    );
    assert_eq!(ticket.device_kind, DeviceKind::Gui);
    assert_eq!(uri.parse::<InviteParts>().unwrap(), parts);
}

#[test]
fn a_code_may_carry_dashes_spaces_and_upper_case() {
    let uri = link("").replace(CODE, "0011-2233+4455-6677-8899-AABB-CCDD-EEFF");
    let parts = InviteParts::parse(&uri).unwrap();
    assert_eq!(parts, InviteParts::parse(&link("")).unwrap());
}

#[test]
fn debug_never_shows_the_code_or_key() {
    let parts = InviteParts::parse(&link("")).unwrap();
    let debug = format!("{parts:?}");
    assert!(!debug.contains(CODE), "{debug}");
    assert!(!debug.contains(&hex(&KEY)), "{debug}");
    assert!(debug.contains("redacted"), "{debug}");
}

#[test]
fn a_missing_scheme_or_overlong_link_is_refused_as_the_uri() {
    assert_eq!(field_of(""), "uri");
    assert_eq!(
        field_of(&link("").replace("hn-code://pair?", "https://pair?")),
        "uri"
    );
    assert_eq!(
        field_of(&link("").replace("hn-code://", "HN-CODE://")),
        "uri"
    );
    let long = link(&format!("&x={}", "a".repeat(protocol::MAX_INVITE_URI)));
    assert_eq!(field_of(&long), "uri");
}

#[test]
fn missing_parameters_are_named() {
    let full = link("");
    for (name, uri) in [
        ("key", full.replace(&format!("key={}&", hex(&KEY)), "")),
        ("invite", full.replace(&format!("&invite={INVITE}"), "")),
        ("code", full.replace(&format!("&code={CODE}"), "")),
        (
            "endpoint",
            full.replace("&endpoint=tcp%3A%2F%2F10.0.0.1%3A7700", ""),
        ),
    ] {
        assert_eq!(field_of(&uri), name, "{uri}");
    }
}

#[test]
fn malformed_parameters_are_named_without_echoing_the_code() {
    let full = link("");
    for (name, uri) in [
        ("key", full.replace(&hex(&KEY), &hex(&[7; 31]))),
        ("key", full.replace(&hex(&KEY), &"zz".repeat(32))),
        ("invite", full.replace(INVITE, "not-a-uuid")),
        ("code", full.replace(CODE, SHORT_CODE)),
        ("code", full.replace(CODE, &format!("{CODE}00"))),
        ("code", full.replace(CODE, &format!("{}%zz", SHORT_CODE))),
        ("endpoint", link("&endpoint=")),
        ("endpoint", link("&endpoint=%E2%28")),
        ("master", link(&format!("&master={}", hex(&[1; 31])))),
        ("label", link(&format!("&label={}", "a".repeat(65)))),
    ] {
        assert_eq!(field_of(&uri), name, "{uri}");
    }
}

#[test]
fn a_master_that_does_not_match_the_key_is_refused() {
    let other = MasterId::from_static_pub(&[8; 32]);
    assert_eq!(field_of(&link(&format!("&master={other}"))), "master");
}

#[test]
fn repeated_single_parameters_are_refused_not_replaced() {
    assert_eq!(field_of(&link(&format!("&key={}", hex(&[8; 32])))), "key");
    assert_eq!(field_of(&link(&format!("&code={CODE}"))), "code");
    assert_eq!(field_of(&link(&format!("&invite={INVITE}"))), "invite");
    assert_eq!(field_of(&link("&label=a&label=b")), "label");
}

#[test]
fn endpoints_are_bounded() {
    let at_bound = "&endpoint=h".repeat(MAX_INVITE_ENDPOINTS - 1);
    assert_eq!(
        InviteParts::parse(&link(&at_bound))
            .unwrap()
            .endpoints()
            .len(),
        MAX_INVITE_ENDPOINTS
    );
    assert_eq!(
        field_of(&link(&format!("{at_bound}&endpoint=h"))),
        "endpoint"
    );
}

#[test]
fn a_blank_label_means_none_and_unknown_parameters_are_ignored() {
    let parts = InviteParts::parse(&link("&label=+&x=%zz&flag")).unwrap();
    assert_eq!(parts.label(), None);
}
