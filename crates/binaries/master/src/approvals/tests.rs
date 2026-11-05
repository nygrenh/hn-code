use crate::prelude::*;

use super::{
    ApprovalRegistry, Arc, Duration, Frame, Id, MAX_SUBSCRIBERS, Message, ToolApprovalOutcome,
    ToolApprovalRequest, ToolApprovalResponse,
};

fn request() -> ToolApprovalRequest {
    ToolApprovalRequest {
        approval_id: Id::new_v4().expect("fixture identifiers should generate"),
        session_id: Id::new_v4().expect("fixture identifiers should generate"),
        tool_call_id: "call-1".into(),
        tool_name: "run_command".into(),
        arguments: "{}".into(),
        timeout_ms: protocol::TOOL_APPROVAL_TIMEOUT_MS,
    }
}
#[tokio::test]
async fn wrong_session_call_duplicate_and_expired_responses_do_not_authorize() {
    let registry = Arc::new(ApprovalRegistry::default());
    let mut subscription = registry.subscribe().unwrap();
    let valid = request();
    let (guard, receiver) = registry
        .register(
            valid.clone(),
            &codec_json::JsonCodec::default(),
            Duration::from_secs(1),
        )
        .unwrap()
        .unwrap();
    registry
        .respond(
            Id::new_v4().expect("fixture identifiers should generate"),
            valid.approval_id,
            &valid.tool_call_id,
            ToolApprovalResponse::Approve,
        )
        .unwrap_err();
    registry
        .respond(
            valid.session_id,
            valid.approval_id,
            "wrong",
            ToolApprovalResponse::Approve,
        )
        .unwrap_err();
    let notification = tokio::time::timeout(Duration::from_secs(1), subscription.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        notification,
        Frame::new(Message::ToolApprovalRequest(valid.clone()))
    );
    registry
        .respond(
            valid.session_id,
            valid.approval_id,
            &valid.tool_call_id,
            ToolApprovalResponse::Deny,
        )
        .unwrap();
    registry
        .respond(
            valid.session_id,
            valid.approval_id,
            &valid.tool_call_id,
            ToolApprovalResponse::Approve,
        )
        .unwrap_err();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), receiver)
            .await
            .unwrap()
            .unwrap(),
        ToolApprovalOutcome::Denied
    );
    drop(guard);
    assert!(registry.list(valid.session_id).unwrap().is_empty());
    let expired = request();
    let (_guard, _receiver) = registry
        .register(
            expired.clone(),
            &codec_json::JsonCodec::default(),
            Duration::from_millis(1),
        )
        .unwrap()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(5)).await;
    registry
        .respond(
            expired.session_id,
            expired.approval_id,
            &expired.tool_call_id,
            ToolApprovalResponse::Approve,
        )
        .unwrap_err();
    assert!(registry.list(expired.session_id).unwrap().is_empty());
}
#[tokio::test]
async fn disconnect_and_dropped_wait_remove_or_deny_pending_approvals() {
    let registry = Arc::new(ApprovalRegistry::default());
    let valid = request();
    assert!(
        registry
            .register(
                valid.clone(),
                &codec_json::JsonCodec::default(),
                Duration::from_secs(1)
            )
            .unwrap()
            .is_none()
    );
    let subscription = registry.subscribe().unwrap();
    let (guard, receiver) = registry
        .register(
            valid.clone(),
            &codec_json::JsonCodec::default(),
            Duration::from_secs(1),
        )
        .unwrap()
        .unwrap();
    drop(subscription);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), receiver)
            .await
            .unwrap()
            .unwrap(),
        ToolApprovalOutcome::Disconnected
    );
    drop(guard);
    assert!(registry.list(valid.session_id).unwrap().is_empty());
    let _subscription = registry.subscribe().unwrap();
    let (guard, _receiver) = registry
        .register(
            valid.clone(),
            &codec_json::JsonCodec::default(),
            Duration::from_secs(1),
        )
        .unwrap()
        .unwrap();
    drop(guard);
    registry
        .respond(
            valid.session_id,
            valid.approval_id,
            &valid.tool_call_id,
            ToolApprovalResponse::Approve,
        )
        .unwrap_err();
}
#[test]
fn pending_and_subscriber_resources_are_bounded() {
    let registry = Arc::new(ApprovalRegistry::default());
    let _subscription = registry.subscribe().unwrap();
    let mut pending = Vec::new();
    for _ in 0..protocol::MAX_PENDING_TOOL_APPROVALS {
        pending.push(
            registry
                .register(
                    request(),
                    &codec_json::JsonCodec::default(),
                    Duration::from_secs(1),
                )
                .unwrap()
                .unwrap(),
        );
    }
    assert_eq!(
        registry
            .register(
                request(),
                &codec_json::JsonCodec::default(),
                Duration::from_secs(1)
            )
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Resource
    );
    drop(pending);
    let mut subscribers = Vec::new();
    for _ in 1..MAX_SUBSCRIBERS {
        subscribers.push(registry.subscribe().unwrap());
    }
    assert_eq!(
        registry.subscribe().err().unwrap().kind(),
        ErrorKind::Resource
    );
}
