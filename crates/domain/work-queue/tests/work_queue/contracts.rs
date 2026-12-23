//! Value validation, redaction and auto-trait contracts.

use hn_code_work_queue::{
    ApprovalTimeout, Argv, Attachment, AttachmentName, ContentPreview, Error, ExecuteTimeout,
    FailureMessage, Holding, InlineText, ItemRevision, MessageContent, ResourceTable, RulePattern,
    Schedule, SetPolicy, Title, TurnMessage, WorkCommand, WorkItem, WorkQueue, WorkingDir,
    re_exports::BlobDigest,
};

const fn assert_send_sync<T: Send + Sync>() {}

const _: () = {
    assert_send_sync::<WorkQueue>();
    assert_send_sync::<WorkItem>();
    assert_send_sync::<WorkCommand>();
    assert_send_sync::<ResourceTable>();
    assert_send_sync::<Holding>();
    assert_send_sync::<Schedule>();
    assert_send_sync::<Error>();
};

#[test]
fn working_dir_accepts_only_normalised_relative_paths() {
    for good in ["", "src", "src/deep/dir", ".config", "a..b"] {
        assert!(WorkingDir::new(good).is_ok(), "{good}");
    }
    for bad in ["/etc", "..", "a/../b", "./a", "a/", "a//b", "a\\b", "a\0b"] {
        assert!(WorkingDir::new(bad).is_err(), "{bad}");
    }
    assert!(WorkingDir::new("a".repeat(1024)).is_ok());
    assert!(WorkingDir::new("a".repeat(1025)).is_err());
}

#[test]
fn argv_enforces_count_program_nul_and_encoded_size() {
    let arg = |text: &str| text.to_owned();
    assert!(Argv::new(vec![arg("ls"), arg("")]).is_ok());
    assert!(Argv::new(Vec::new()).is_err());
    assert!(Argv::new(vec![arg("")]).is_err());
    assert!(Argv::new(vec![arg("a\0b")]).is_err());
    assert!(Argv::new(vec![arg("a"); 256]).is_ok());
    assert!(Argv::new(vec![arg("a"); 257]).is_err());
    assert!(Argv::new(vec![arg(&"a".repeat(16_381))]).is_ok());
    assert!(Argv::new(vec![arg(&"a".repeat(16_382))]).is_err());
}

#[test]
fn bounded_values_reject_values_outside_their_stored_bounds() {
    assert!(InlineText::new("a".repeat(24_576)).is_ok());
    assert!(InlineText::new("a".repeat(24_577)).is_err());
    assert!(ContentPreview::new("a".repeat(2049)).is_err());
    assert!(Title::new("a".repeat(201)).is_err());
    assert!(RulePattern::new("").is_err());
    for bad in ["", "a/b", "a\0b"] {
        assert!(AttachmentName::new(bad).is_err(), "{bad}");
    }
}

#[test]
fn numeric_values_reject_values_outside_their_ranges() {
    assert!(ItemRevision::new(0).is_err());
    assert!(ExecuteTimeout::from_millis(999).is_err());
    assert!(ExecuteTimeout::from_millis(1000).is_ok());
    assert!(ExecuteTimeout::from_millis(1_800_000).is_ok());
    assert!(ExecuteTimeout::from_millis(1_800_001).is_err());
    assert!(ApprovalTimeout::from_millis(29_999).is_err());
    assert!(ApprovalTimeout::from_millis(86_400_000).is_ok());
    assert!(ApprovalTimeout::from_millis(86_400_001).is_err());
}

#[test]
fn message_bounds_cover_blob_size_and_attachment_count() {
    let digest = BlobDigest::from_bytes([1; 32]);
    let preview = ContentPreview::new("p").unwrap();
    assert!(
        MessageContent::blob(
            digest,
            preview.clone(),
            64 * 1024 * 1024,
            hn_code_work_queue::UploadMediaType::new("text/plain").unwrap()
        )
        .is_ok()
    );
    assert!(
        MessageContent::blob(
            digest,
            preview,
            64 * 1024 * 1024 + 1,
            hn_code_work_queue::UploadMediaType::new("text/plain").unwrap()
        )
        .is_err()
    );
    let attachment = Attachment {
        digest,
        name: AttachmentName::new("a").unwrap(),
        size: 1,
        media_type: hn_code_work_queue::UploadMediaType::new("text/plain").unwrap(),
    };
    let content = MessageContent::inline("x").unwrap();
    assert!(TurnMessage::new(content.clone(), vec![attachment.clone(); 16]).is_ok());
    assert!(TurnMessage::new(content, vec![attachment; 17]).is_err());
}

#[test]
fn policy_bounds_rule_changes() {
    use hn_code_work_queue::{PolicyRuleChange, ProfileChoice, TimeoutChoice, re_exports::RuleId};
    let change = PolicyRuleChange::Remove(RuleId::from_bytes([1; 16]));
    let policy = |count: usize| {
        SetPolicy::new(
            None,
            ProfileChoice::Keep,
            TimeoutChoice::Keep,
            vec![change.clone(); count],
        )
    };
    assert!(policy(32).is_ok());
    assert!(policy(33).is_err());
}

#[test]
fn debug_output_hides_user_text_but_is_not_empty() {
    let secret = "hunter2";
    let values = [
        format!("{:?}", InlineText::new(secret).unwrap()),
        format!("{:?}", Argv::new(vec![secret.to_owned()]).unwrap()),
        format!("{:?}", FailureMessage::truncated(secret)),
        format!("{:?}", MessageContent::inline(secret).unwrap()),
    ];
    for value in values {
        assert!(!value.contains(secret), "{value}");
        assert!(!value.is_empty());
    }
}
