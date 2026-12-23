//! Body decode and write rules: E3, E4, E6, E8, E10, E11 and field checks.
use crate::prelude::*;

use id_base::{BlockId, ItemId, RuleId, TurnId};
use integrity_base::BlobDigest;

use super::{SESSION, decode_body, meta};
use crate::{
    AllowRule, AllowRuleAdded, BlobRef, BlockAbortReason, BlockAborted, BlockCompleted,
    BoundedBytes, BoundedText, Content, Effect, Ext, MAX_BLOB_BYTES, Matcher, MediaType, Mode,
    Recovered, RecoveryReason, SessionCreated, TitleSet,
};

fn encode<T: serde::Serialize>(value: &T) -> Vec<u8> {
    serde_base::encode(value).unwrap()
}

fn block_aborted_body(ext: Vec<Ext>) -> Vec<u8> {
    let body = BlockAborted {
        turn_id: TurnId::from_bytes([1; 16]),
        block_id: BlockId::from_bytes([2; 16]),
        reason: BlockAbortReason::Interrupted,
        ext: ExtList::empty(),
    };
    let mut bytes = encode(&body);
    bytes.pop();
    bytes.extend(encode(&ext));
    bytes
}

fn ext(tag: u16) -> Ext {
    Ext {
        tag,
        value: BoundedBytes::new(vec![tag as u8]).unwrap(),
    }
}

fn write(body: impl Into<EventBody>) -> Result<EventRecord, Error> {
    EventRecord::new(ChainLink::genesis(SESSION), meta(), &body.into())
}

fn rule(matcher: Matcher, pattern: &str) -> AllowRule {
    AllowRule {
        rule_id: RuleId::from_bytes([4; 16]),
        tool_name: BoundedText::new("shell").unwrap(),
        effect: Effect::RunProcess,
        matcher,
        pattern: BoundedText::new(pattern).unwrap(),
        environment: None,
    }
}

#[test]
fn only_a_process_rule_names_an_environment() {
    let added = |effect| AllowRuleAdded {
        rule: AllowRule {
            effect,
            environment: Some(integrity_base::EnvironmentIdentity::from_bytes([1; 32])),
            ..rule(Matcher::Any, "")
        },
        approval_id: None,
        ext: ExtList::empty(),
    };
    write(added(Effect::RunProcess)).unwrap();
    let error = write(added(Effect::WriteWorkspace)).unwrap_err();
    let field = "environment";
    assert_eq!(error.kind(), ErrorKind::InvalidField { field });
}

#[test]
fn body_decode_rejects_bool_byte_two() {
    let body = BlockCompleted {
        turn_id: TurnId::from_bytes([1; 16]),
        block_id: BlockId::from_bytes([2; 16]),
        content: Content::Inline(BoundedText::new("x").unwrap()),
        partial: false,
        ext: ExtList::empty(),
    };
    let mut bytes = encode(&body);
    let bool_at = bytes.len() - 2;
    assert_eq!(bytes.get(bool_at), Some(&0));
    if let Some(byte) = bytes.get_mut(bool_at) {
        *byte = 2;
    }
    let error = decode_body(EventKind::BLOCK_COMPLETED, bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Decode);
}

#[test]
fn body_decode_rejects_non_minimal_varint() {
    let body = Recovered {
        reason: RecoveryReason::Crash,
        prior_fence: 5,
        items: Default::default(),
        ext: ExtList::empty(),
    };
    let mut bytes = encode(&body);
    assert_eq!(bytes.first(), Some(&1));
    bytes.splice(0..1, [0x81, 0x00]);
    let error = decode_body(EventKind::RECOVERED, bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NonCanonical);
}

#[test]
fn body_decode_rejects_trailing_bytes() {
    let mut bytes = block_aborted_body(vec![]);
    bytes.push(0);
    let error = decode_body(EventKind::BLOCK_ABORTED, bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TrailingBytes);
}

#[test]
fn body_decode_rejects_unsorted_and_duplicate_ext_tags() {
    for tags in [vec![2, 1], vec![3, 3]] {
        let bytes = block_aborted_body(tags.into_iter().map(ext).collect());
        let error = decode_body(EventKind::BLOCK_ABORTED, bytes).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Decode);
    }
}

#[test]
fn body_decode_rejects_more_than_eight_ext_entries() {
    let bytes = block_aborted_body((1..=9).map(ext).collect());
    let error = decode_body(EventKind::BLOCK_ABORTED, bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Decode);
}

#[test]
fn unknown_ext_tags_decode_and_are_preserved() {
    let bytes = block_aborted_body(vec![ext(1), ext(40)]);
    let body = decode_body(EventKind::BLOCK_ABORTED, bytes.clone()).unwrap();
    let EventBody::BlockAborted(aborted) = body else {
        panic!("expected BlockAborted");
    };
    assert_eq!(aborted.ext.as_slice().len(), 2);
    assert_eq!(aborted.ext.get(40), Some(&ext(40)));
    assert_eq!(encode(aborted.as_ref()), bytes);
    let error = write(*aborted).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnregisteredExt);
}

#[test]
fn body_decode_rejects_over_bound_string() {
    let bytes = encode(&("t".repeat(201), 1_u16, None::<ItemId>, Vec::<Ext>::new()));
    let error = decode_body(EventKind::TITLE_SET, bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Decode);
    let at_bound = encode(&("t".repeat(200), 1_u16, None::<ItemId>, Vec::<Ext>::new()));
    decode_body(EventKind::TITLE_SET, at_bound).unwrap();
}

#[test]
fn body_decode_rejects_bad_utf8() {
    let bytes = vec![2, 0xff, 0xfe, 1, 0, 0];
    let error = decode_body(EventKind::TITLE_SET, bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Decode);
}

#[test]
fn unknown_code_decodes_preserved_and_is_not_writable() {
    let mut bytes = encode(&SessionCreated {
        master_id: id_base::MasterId::from_bytes([1; 32]),
        project_id: id_base::ProjectId::from_bytes([2; 16]),
        mode: Mode::Ask,
        default_profile_id: None,
        ext: ExtList::empty(),
    });
    // master id (32) + project id (16), then the mode code.
    bytes.splice(48..49, encode(&999_u16));
    let body = decode_body(EventKind::SESSION_CREATED, bytes.clone()).unwrap();
    let EventBody::SessionCreated(created) = body else {
        panic!("expected SessionCreated");
    };
    assert_eq!(created.mode, Mode::Unknown(999));
    assert_eq!(created.mode.code(), 999);
    assert_eq!(encode(created.as_ref()), bytes);
    let error = write(*created).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::UnregisteredCode {
            code: "Mode",
            value: 999
        }
    );
}

#[test]
fn code_zero_decodes_as_unknown() {
    assert_eq!(Mode::from_code(0), Mode::Unknown(0));
    assert_eq!(Mode::from_code(3), Mode::Agent);
}

#[test]
fn writer_rejects_allow_rule_pattern_matcher_mismatch() {
    let added = |rule| AllowRuleAdded {
        rule,
        approval_id: None,
        ext: ExtList::empty(),
    };
    write(added(rule(Matcher::Any, ""))).unwrap();
    write(added(rule(Matcher::ArgvPrefix, "git"))).unwrap();
    for bad in [rule(Matcher::Any, "x"), rule(Matcher::PathGlob, "")] {
        let error = write(added(bad)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidField { field: "pattern" });
    }
}

#[test]
fn blob_size_over_limit_is_rejected_on_write_and_read() {
    let blob = BlobRef {
        digest: BlobDigest::from_bytes([1; 32]),
        size: MAX_BLOB_BYTES + 1,
        media_type: MediaType::new("text/plain").unwrap(),
    };
    let body = BlockCompleted {
        turn_id: TurnId::from_bytes([1; 16]),
        block_id: BlockId::from_bytes([2; 16]),
        content: Content::Blob {
            blob,
            preview: BoundedText::default(),
        },
        partial: true,
        ext: ExtList::empty(),
    };
    let expected = ErrorKind::InvalidField { field: "size" };
    assert_eq!(write(body.clone()).unwrap_err().kind(), expected);
    let error = decode_body(EventKind::BLOCK_COMPLETED, encode(&body)).unwrap_err();
    assert_eq!(error.kind(), expected);
}

#[test]
fn validated_names_reject_bad_syntax() {
    for bad in ["text", "/plain", "te xt/plain", "a/"] {
        MediaType::new(bad).unwrap_err();
    }
    MediaType::new("application/vnd.hn-code.diff+postcard").unwrap();
    crate::AttachmentName::new("a/b").unwrap_err();
    crate::AttachmentName::new("a\0b").unwrap_err();
    crate::AttachmentName::new("").unwrap_err();
    crate::GitRev::new("A".repeat(40)).unwrap_err();
    crate::GitRev::new("a".repeat(41)).unwrap_err();
    crate::GitRev::new("0".repeat(40)).unwrap();
}

#[test]
fn bounded_constructors_reject_over_bound_values() {
    let error = BoundedText::<3>::new("abcd").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TooLong { max: 3, actual: 4 });
    crate::BoundedVec::<u32, 1>::new(vec![1, 2]).unwrap_err();
    ExtList::new(vec![ext(2), ext(1)]).unwrap_err();
    ExtList::new(vec![ext(1), ext(2)]).unwrap();
}

#[test]
fn title_body_shape_matches_the_spec_layout() {
    let title = TitleSet {
        title: BoundedText::new("ab").unwrap(),
        source: crate::TitleSource::Auto,
        item_id: None,
        ext: ExtList::empty(),
    };
    assert_eq!(encode(&title), [2, b'a', b'b', 1, 0, 0]);
}
