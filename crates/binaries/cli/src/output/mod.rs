use crate::prelude::*;

use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct Output<'a> {
    command: &'a str,
    request_id: Option<String>,
    session_id: Option<String>,
    outcome: &'a str,
    content: Option<&'a str>,
    status: Status<'a>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Status<'a> {
    State { event_count: usize, complete: bool },
    Error { error: &'a str },
}

impl<'a> Output<'a> {
    pub(crate) fn success(
        command: &'a str,
        request_id: Option<RequestId>,
        session_id: SessionId,
        outcome: &'a str,
        content: Option<&'a str>,
        event_count: usize,
        complete: bool,
    ) -> Self {
        Self {
            command,
            request_id: request_id.map(|id| id.into_uuid().to_string()),
            session_id: Some(session_id.into_uuid().to_string()),
            outcome,
            content,
            status: Status::State {
                event_count,
                complete,
            },
        }
    }

    pub(crate) fn failure(
        command: &'a str,
        request_id: Option<RequestId>,
        session_id: Option<SessionId>,
        error: &'a str,
    ) -> Self {
        Self {
            command,
            request_id: request_id.map(|id| id.into_uuid().to_string()),
            session_id: session_id.map(|id| id.into_uuid().to_string()),
            outcome: "error",
            content: None,
            status: Status::Error { error },
        }
    }

    pub(crate) fn write(&self) -> Result<(), Error> {
        let json = serde_json::to_string(self)
            .map_err(|error| cli_err!(Output, "failed to encode command output", error,))?;
        println!("{json}");
        Ok(())
    }
}

#[derive(Serialize)]
pub(crate) struct QueueOutput<'a> {
    command: &'a str,
    request_id: Option<String>,
    outcome: &'a str,
    queue_revision: u64,
    cursor: Option<u64>,
    items: Vec<QueueItemOutput>,
}

#[derive(Serialize)]
struct QueueItemOutput {
    item_id: String,
    session_id: String,
    state: protocol::WireQueueItemState,
    position: u64,
    item_revision: u64,
    queue_revision: u64,
}

impl<'a> QueueOutput<'a> {
    pub(crate) fn accepted(
        command: &'a str,
        request_id: RequestId,
        response: &protocol::QueueAcceptedResponse,
    ) -> Result<(), Error> {
        Self {
            command,
            request_id: Some(request_id.into_uuid().to_string()),
            outcome: "queued",
            queue_revision: response.item.queue_revision,
            cursor: None,
            items: vec![queue_item(&response.item)],
        }
        .write()
    }
    pub(crate) fn snapshot(
        command: &'a str,
        request_id: RequestId,
        cache: &client_core::QueueCache,
    ) -> Result<(), Error> {
        Self {
            command,
            request_id: Some(request_id.into_uuid().to_string()),
            outcome: "snapshot",
            queue_revision: cache.queue_revision(),
            cursor: Some(cache.cursor()),
            items: cache.items().into_iter().map(queue_item).collect(),
        }
        .write()
    }
    pub(crate) fn detail(
        command: &'a str,
        request_id: RequestId,
        response: &protocol::QueueItemDetailResponse,
    ) -> Result<(), Error> {
        #[derive(Serialize)]
        struct Detail<'a> {
            command: &'a str,
            request_id: String,
            item: &'a protocol::WireQueueItemSummary,
            payload: &'a protocol::WireQueueItemPayload,
        }
        let output = Detail {
            command,
            request_id: request_id.into_uuid().to_string(),
            item: &response.item,
            payload: &response.payload,
        };
        println!(
            "{}",
            serde_json::to_string(&output).map_err(|error| cli_err!(
                Output,
                "failed to encode queue detail output",
                error,
            ))?
        );
        Ok(())
    }

    pub(crate) fn changed(
        command: &'a str,
        response: &protocol::QueueChangedResponse,
    ) -> Result<(), Error> {
        Self {
            command,
            request_id: response.request_id.map(|id| id.to_string()),
            outcome: "changed",
            queue_revision: response.item.queue_revision,
            cursor: Some(response.sequence),
            items: vec![queue_item(&response.item)],
        }
        .write()
    }
    fn write(&self) -> Result<(), Error> {
        println!(
            "{}",
            serde_json::to_string(self).map_err(|error| cli_err!(
                Output,
                "failed to encode queue output",
                error
            ))?
        );
        Ok(())
    }
}

fn queue_item(item: &protocol::WireQueueItemSummary) -> QueueItemOutput {
    QueueItemOutput {
        item_id: item.item_id.to_string(),
        session_id: item.session_id.to_string(),
        state: item.state,
        position: item.position,
        item_revision: item.item_revision,
        queue_revision: item.queue_revision,
    }
}

#[derive(Serialize)]
struct SessionListEntry {
    session_id: String,
    project_id: String,
    created_at_seconds: i64,
    status: String,
}

#[derive(Serialize)]
pub(crate) struct SessionListOutput<'a> {
    command: &'a str,
    request_id: String,
    sessions: Vec<SessionListEntry>,
    has_more: bool,
}

impl<'a> SessionListOutput<'a> {
    pub(crate) fn write(
        command: &'a str,
        request_id: RequestId,
        response: &protocol::SessionListResponse,
    ) -> Result<(), Error> {
        let output = Self {
            command,
            request_id: request_id.into_uuid().to_string(),
            sessions: response
                .sessions
                .iter()
                .map(|summary| SessionListEntry {
                    session_id: summary.session_id.to_string(),
                    project_id: summary.project_id.to_string(),
                    created_at_seconds: summary.created_at.seconds,
                    status: summary.status.clone(),
                })
                .collect(),
            has_more: response.has_more,
        };
        let json = serde_json::to_string(&output)
            .map_err(|error| cli_err!(Output, "failed to encode session list output", error,))?;
        println!("{json}");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_output_matches_the_machine_contract() {
        let session_id =
            SessionId::from_uuid("00000000-0000-4000-8000-000000000002".parse().unwrap());
        let request_id =
            RequestId::from_uuid("00000000-0000-4000-8000-000000000001".parse().unwrap());
        let output = Output::success(
            "message",
            Some(request_id),
            session_id,
            "committed",
            Some("answer"),
            3,
            false,
        );
        assert_eq!(
            serde_json::to_string(&output).unwrap(),
            r#"{"command":"message","request_id":"00000000-0000-4000-8000-000000000001","session_id":"00000000-0000-4000-8000-000000000002","outcome":"committed","content":"answer","status":{"event_count":3,"complete":false}}"#
        );
    }

    #[test]
    fn errors_expose_only_the_safe_message() {
        let output = Output::failure("message", None, None, "master connection failed");
        assert_eq!(
            serde_json::to_string(&output).unwrap(),
            r#"{"command":"message","request_id":null,"session_id":null,"outcome":"error","content":null,"status":{"error":"master connection failed"}}"#
        );
    }

    #[test]
    fn failure_output_preserves_known_correlation() {
        let session_id =
            SessionId::from_uuid("00000000-0000-4000-8000-000000000002".parse().unwrap());
        let request_id =
            RequestId::from_uuid("00000000-0000-4000-8000-000000000001".parse().unwrap());
        let output = Output::failure(
            "checkpoint",
            Some(request_id),
            Some(session_id),
            "transport failed",
        );
        assert_eq!(
            serde_json::to_string(&output).unwrap(),
            r#"{"command":"checkpoint","request_id":"00000000-0000-4000-8000-000000000001","session_id":"00000000-0000-4000-8000-000000000002","outcome":"error","content":null,"status":{"error":"transport failed"}}"#
        );
    }
}
