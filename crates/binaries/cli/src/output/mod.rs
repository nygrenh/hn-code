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
pub(crate) struct ExecutionOutput {
    command: &'static str,
    request_id: String,
    session_id: String,
    outcome: protocol::ExecutionOutcome,
    stdout_artifact: Option<String>,
    stderr_artifact: Option<String>,
    stdout_truncated: bool,
    stderr_truncated: bool,
}

impl ExecutionOutput {
    pub(crate) fn write(response: &protocol::ExecutionResponse) -> Result<(), Error> {
        let digest = |value: Option<[u8; 32]>| {
            value.map(|bytes| bytes.iter().map(|byte| format!("{byte:02x}")).collect())
        };
        let output = Self {
            command: "execute",
            request_id: response.request_id.to_string(),
            session_id: response.session_id.to_string(),
            outcome: response.outcome,
            stdout_artifact: digest(response.stdout_artifact),
            stderr_artifact: digest(response.stderr_artifact),
            stdout_truncated: response.stdout_truncated,
            stderr_truncated: response.stderr_truncated,
        };
        let json = serde_json::to_string(&output)
            .map_err(|error| cli_err!(Output, "failed to encode execution output", error,))?;
        println!("{json}");
        Ok(())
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
