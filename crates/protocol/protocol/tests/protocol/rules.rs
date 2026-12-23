//! Allow-rule identities on the wire.

use hn_code_protocol::re_exports::RuleId;
use hn_code_protocol::{AllowRuleW, OpenEnum, RuleMatcher, ToolEffect};

const RULE: [u8; 16] = [
    0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0x4c, 0xde, 0x8f, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd,
];

fn rule() -> AllowRuleW {
    let matcher: OpenEnum = RuleMatcher::Any.to_open().expect("any encodes");
    AllowRuleW {
        rule_id: RuleId::from_bytes(RULE),
        tool: "run_command".to_owned(),
        effect: ToolEffect::RUN_PROCESS,
        matcher,
        environment: None,
    }
}

#[test]
fn allow_rule_id_is_uuid_text_in_json_and_round_trips() {
    let json = serde_json::to_value(rule()).expect("encode");
    assert_eq!(json["rule_id"], "01234567-89ab-4cde-8f01-23456789abcd");
    let decoded: AllowRuleW = serde_json::from_value(json).expect("decode");
    assert_eq!(decoded, rule());
}

#[test]
fn allow_rule_id_is_sixteen_raw_bytes_in_postcard_and_round_trips() {
    let bytes = postcard::to_allocvec(&rule()).expect("encode");
    assert_eq!(bytes.get(..16), Some(RULE.as_slice()));
    let decoded: AllowRuleW = postcard::from_bytes(&bytes).expect("decode");
    assert_eq!(decoded, rule());
}

#[test]
fn json_rule_id_that_is_not_a_uuid_is_rejected() {
    let mut json = serde_json::to_value(rule()).expect("encode");
    json["rule_id"] = serde_json::json!(1);
    serde_json::from_value::<AllowRuleW>(json).unwrap_err();
}
