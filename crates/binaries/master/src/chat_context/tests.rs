use crate::prelude::*;

use super::{INPUT_BYTES, WORKSPACE_BYTES, shorten_workspace};
use agent::ChatRequest;
use id_base::{RequestId, SessionId};
use std::sync::Arc;
use time_base::Timestamp;

struct UnusedProvider;
impl agent::ModelProvider for UnusedProvider {
    fn complete<'a>(
        &'a self,
        _request: ChatRequest,
    ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
        Box::pin(async { panic!("context construction must not call a provider") })
    }
}

#[tokio::test]
async fn non_conversation_events_do_not_displace_recent_conversation() {
    let service = crate::config::open_master("sqlite::memory:").await.unwrap();
    let session_id = SessionId::new().unwrap();
    service
        .start_session(
            session_id,
            id_base::ProjectId::new().unwrap(),
            Timestamp::UNIX_EPOCH,
        )
        .await
        .unwrap();
    for index in 0..5 {
        let request = RequestId::new().unwrap();
        service
            .append_message_command(
                session_id,
                request,
                id_base::CommandIdentity::from_bytes([index + 1; 32]),
                Timestamp::UNIX_EPOCH,
                format!("question {index}"),
            )
            .await
            .unwrap();
        service
            .append_assistant_response(
                session_id,
                request,
                Timestamp::UNIX_EPOCH,
                format!("answer {index}"),
            )
            .await
            .unwrap();
    }
    for index in 0..50 {
        service
            .create_checkpoint_event(
                session_id,
                Timestamp::UNIX_EPOCH,
                format!("checkpoint {index}"),
            )
            .await
            .unwrap();
    }
    let event = service
        .append_message_event(session_id, Timestamp::UNIX_EPOCH, "current")
        .await
        .unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(UnusedProvider)).unwrap();
    let request = endpoint
        .build_chat_request(
            RequestId::new().unwrap(),
            session_id.into_uuid(),
            event.sequence(),
            "current".into(),
        )
        .await
        .unwrap();
    assert_eq!(request.content(), "current");
    assert_eq!(request.history().len(), 10);
    assert_eq!(request.history().last().unwrap().content(), "answer 4");
    assert!(request.context_stats().total_input_bytes <= INPUT_BYTES);
}

#[test]
fn workspace_summary_truncation_is_explicit_and_utf8_safe() {
    let text = "🙂".repeat(WORKSPACE_BYTES);
    let retained = shorten_workspace(text);
    assert!(retained.len() <= WORKSPACE_BYTES);
    assert!(retained.ends_with("[workspace status truncated]"));
}
