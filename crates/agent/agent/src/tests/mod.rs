use crate::prelude::*;

use std::{
    error::Error as StdError,
    fmt,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Waker},
};

mod context_budget;
mod tool_properties;

#[test]
fn constructors_validate_empty_whitespace_and_utf8_byte_limits() {
    let request_id = TurnId::random().unwrap();

    let empty_request = ChatRequest::try_new(request_id, Vec::new(), "").unwrap_err();
    assert_eq!(empty_request.kind(), ErrorKind::InvalidRequest);

    let whitespace = ChatRequest::try_new(request_id, Vec::new(), " \n\t").unwrap();
    assert_eq!(whitespace.content(), " \n\t");

    let request_exact = "é".repeat(32_768);
    assert_eq!(request_exact.len(), 64 * 1024);
    ChatRequest::try_new(request_id, Vec::new(), request_exact).unwrap();

    let request_over = format!("{}a", "é".repeat(32_768));
    assert_eq!(request_over.len(), 64 * 1024 + 1);
    let request_error = ChatRequest::try_new(request_id, Vec::new(), request_over).unwrap_err();
    assert_eq!(request_error.kind(), ErrorKind::InvalidRequest);

    let empty_response = ChatResponse::try_new("").unwrap_err();
    assert_eq!(empty_response.kind(), ErrorKind::InvalidResponse);

    let response_exact = format!("{}a", "€".repeat(87_381));
    assert_eq!(response_exact.len(), 256 * 1024);
    ChatResponse::try_new(response_exact).unwrap();

    let response_over = format!("{}aa", "€".repeat(87_381));
    assert_eq!(response_over.len(), 256 * 1024 + 1);
    let response_error = ChatResponse::try_new(response_over).unwrap_err();
    assert_eq!(response_error.kind(), ErrorKind::InvalidResponse);
}

#[test]
fn getters_and_consuming_content_accessors_preserve_ownership() {
    let request_id = TurnId::random().unwrap();
    let request_content = String::from("request text");
    let history_turn = ChatTurn::try_new(ChatRole::User, "earlier turn").unwrap();
    let request =
        ChatRequest::try_new(request_id, vec![history_turn], request_content.clone()).unwrap();
    assert_eq!(request.request_id(), request_id);
    assert_eq!(request.history().len(), 1);
    let first_turn = request.history().first().unwrap();
    assert_eq!(first_turn.role(), ChatRole::User);
    assert_eq!(first_turn.content(), "earlier turn");
    assert_eq!(request.content(), request_content);
    assert_eq!(request.into_content(), request_content);

    let response_content = String::from("response text");
    let response = ChatResponse::try_new(response_content.clone()).unwrap();
    assert_eq!(response.content(), response_content);
    assert_eq!(response.into_content(), response_content);
}

#[test]
fn debug_redacts_content_and_reports_structural_metadata() {
    let request_id = TurnId::random().unwrap();
    let request_secret = "request secret";
    let history_secret = "history secret";
    let history_turn = ChatTurn::try_new(ChatRole::Assistant, history_secret).unwrap();
    let request = ChatRequest::try_new(request_id, vec![history_turn], request_secret).unwrap();
    let request_debug = format!("{request:?}");
    assert!(!request_debug.is_empty());
    assert!(request_debug.contains("request_id"));
    assert!(request_debug.contains("history_turns"));
    assert!(request_debug.contains("history_bytes"));
    assert!(request_debug.contains("content_bytes"));
    assert!(!request_debug.contains(request_secret));
    assert!(!request_debug.contains(history_secret));

    let response_secret = "response secret";
    let response = ChatResponse::try_new(response_secret).unwrap();
    let response_debug = format!("{response:?}");
    assert!(!response_debug.is_empty());
    assert!(response_debug.contains("content_bytes"));
    assert!(!response_debug.contains(response_secret));
}

#[test]
fn history_is_bounded_by_turn_count_and_total_bytes() {
    let request_id = TurnId::random().unwrap();

    let too_many_turns: Vec<ChatTurn> = (0..41)
        .map(|_| ChatTurn::try_new(ChatRole::User, "turn").unwrap())
        .collect();
    let error = ChatRequest::try_new(request_id, too_many_turns, "hello").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);

    let oversized_history: Vec<ChatTurn> = (0..4)
        .map(|_| ChatTurn::try_new(ChatRole::Assistant, "é".repeat(32_768)).unwrap())
        .collect();
    let error = ChatRequest::try_new(request_id, oversized_history, "hello").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);

    let fitting_history: Vec<ChatTurn> = (0..40)
        .map(|_| ChatTurn::try_new(ChatRole::User, "turn").unwrap())
        .collect();
    let request = ChatRequest::try_new(request_id, fitting_history, "hello").unwrap();
    assert_eq!(request.history().len(), 40);

    let empty_turn = ChatTurn::try_new(ChatRole::User, "").unwrap_err();
    assert_eq!(empty_turn.kind(), ErrorKind::InvalidRequest);
}

#[test]
fn model_port_types_and_trait_objects_are_send_sync() {
    assert_send_sync::<ChatRequest>();
    assert_send_sync::<ChatResponse>();
    assert_send_sync::<ChatOutcome>();
    assert_send_sync::<dyn ModelProvider>();
    assert_send_sync::<Arc<dyn ModelProvider>>();
    assert_send_sync::<ToolDefinition>();
    assert_send_sync::<ToolCallId>();
    assert_send_sync::<ToolCall>();
    assert_send_sync::<ToolResult>();
    assert_send_sync::<ToolActivity>();
    assert_send_sync::<dyn Tool>();
    assert_send_sync::<Arc<dyn Tool>>();
    assert_send_sync::<dyn ApprovalPolicy>();
    assert_send_sync::<Arc<dyn ApprovalPolicy>>();

    let provider = SuccessfulProvider;
    let request = ChatRequest::try_new(TurnId::random().unwrap(), Vec::new(), "hello").unwrap();
    let provider_object: &dyn ModelProvider = &provider;
    let outcome = poll_once(provider_object.complete(request)).unwrap();
    let ChatOutcome::Message(response) = outcome else {
        panic!("expected a message outcome");
    };
    assert_eq!(response.content(), "completed");

    let provider: Arc<dyn ModelProvider> = Arc::new(SuccessfulProvider);
    let request = ChatRequest::try_new(TurnId::random().unwrap(), Vec::new(), "hello").unwrap();
    let outcome = poll_once(provider.complete(request)).unwrap();
    let ChatOutcome::Message(response) = outcome else {
        panic!("expected a message outcome");
    };
    assert_eq!(response.content(), "completed");
}

#[test]
fn fake_provider_returns_success_and_source_bearing_semantic_failure() {
    let success = SuccessfulProvider;
    let request = ChatRequest::try_new(TurnId::random().unwrap(), Vec::new(), "hello").unwrap();
    let outcome = poll_once(success.complete(request)).unwrap();
    let ChatOutcome::Message(response) = outcome else {
        panic!("expected a message outcome");
    };
    assert_eq!(response.into_content(), "completed");

    let failure = FailingProvider;
    let request = ChatRequest::try_new(TurnId::random().unwrap(), Vec::new(), "hello").unwrap();
    let error = poll_once(failure.complete(request)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::RequestFailed);
    assert_eq!(error.to_string(), "provider request failed");
    assert_eq!(
        error.source().expect("source").to_string(),
        "upstream failed"
    );
}

#[test]
fn tool_types_validate_bounds_and_pair_calls_with_results() {
    let call = ToolCall::try_new("call-1", "run_command", "{\"command\":\"ls\"}").unwrap();
    assert_eq!(call.id().as_str(), "call-1");
    assert_eq!(call.name(), "run_command");
    assert_eq!(call.arguments(), "{\"command\":\"ls\"}");

    let empty_id = ToolCall::try_new("", "run_command", "{}").unwrap_err();
    assert_eq!(empty_id.kind(), ErrorKind::InvalidResponse);

    let result = ToolResult::try_new("call-1", "output").unwrap();
    assert_eq!(result.call_id().as_str(), "call-1");
    assert_eq!(result.content(), "output");

    let mismatched_id = ToolResult::try_new("", "output").unwrap_err();
    assert_eq!(mismatched_id.kind(), ErrorKind::InvalidRequest);

    let activity = ToolActivity::try_new(vec![call.clone()], vec![result.clone()]).unwrap();
    assert_eq!(activity.calls().len(), 1);
    assert_eq!(activity.results().len(), 1);

    let unmatched_result = ToolResult::try_new("call-2", "output").unwrap();
    let mismatch = ToolActivity::try_new(vec![call.clone()], vec![unmatched_result]).unwrap_err();
    assert_eq!(mismatch.kind(), ErrorKind::InvalidRequest);

    let duplicate_call = ToolCall::try_new("call-1", "run_command", "{}").unwrap();
    let duplicate_calls =
        ChatOutcome::try_tool_calls(vec![call.clone(), duplicate_call]).unwrap_err();
    assert_eq!(duplicate_calls.kind(), ErrorKind::InvalidResponse);

    let duplicate_call_result = ToolResult::try_new("call-1", "output").unwrap();
    let duplicate_activity = ToolActivity::try_new(
        vec![call.clone(), call],
        vec![result.clone(), duplicate_call_result],
    )
    .unwrap_err();
    assert_eq!(duplicate_activity.kind(), ErrorKind::InvalidRequest);

    let second_call = ToolCall::try_new("call-2", "run_command", "{}").unwrap();
    let duplicate_result = ToolResult::try_new("call-1", "another output").unwrap();
    let duplicate_results = ToolActivity::try_new(
        vec![
            ToolCall::try_new("call-1", "run_command", "{}").unwrap(),
            second_call,
        ],
        vec![result.clone(), duplicate_result],
    )
    .unwrap_err();
    assert_eq!(duplicate_results.kind(), ErrorKind::InvalidRequest);

    let empty_activity = ToolActivity::try_new(Vec::new(), Vec::new()).unwrap_err();
    assert_eq!(empty_activity.kind(), ErrorKind::InvalidRequest);

    let definition = ToolDefinition::try_new("run_command", "runs a shell command", "{}").unwrap();
    assert_eq!(definition.name(), "run_command");
    let empty_name = ToolDefinition::try_new("", "description", "{}").unwrap_err();
    assert_eq!(empty_name.kind(), ErrorKind::InvalidRequest);
}

#[test]
fn chat_request_bounds_tools_and_tool_activity() {
    let request_id = TurnId::random().unwrap();
    let tool = ToolDefinition::try_new("run_command", "runs a shell command", "{}").unwrap();
    let request = ChatRequest::try_new(request_id, Vec::new(), "hello")
        .unwrap()
        .with_tools(vec![tool.clone()])
        .unwrap();
    assert_eq!(request.tools().len(), 1);

    let duplicate = ChatRequest::try_new(request_id, Vec::new(), "hello")
        .unwrap()
        .with_tools(vec![tool.clone(), tool])
        .unwrap_err();
    assert_eq!(duplicate.kind(), ErrorKind::InvalidRequest);

    let call = ToolCall::try_new("call-1", "run_command", "{}").unwrap();
    let result = ToolResult::try_new("call-1", "ok").unwrap();
    let activity = ToolActivity::try_new(vec![call], vec![result]).unwrap();
    let mut request = ChatRequest::try_new(request_id, Vec::new(), "hello").unwrap();
    for _ in 0..8 {
        request = request.with_tool_activity(activity.clone()).unwrap();
    }
    assert_eq!(request.tool_activity().len(), 8);
    let overflow = request.with_tool_activity(activity).unwrap_err();
    assert_eq!(overflow.kind(), ErrorKind::InvalidRequest);
}

#[test]
fn auto_approve_approves_every_call() {
    let call = ToolCall::try_new("call-1", "run_command", "{}").unwrap();
    assert_eq!(AutoApprove.approve(&call), Approval::Approved);
}

#[test]
fn default_stream_is_unavailable_and_performs_no_io() {
    let provider = SuccessfulProvider;
    let request = ChatRequest::try_new(TurnId::random().unwrap(), Vec::new(), "hello").unwrap();
    let provider_object: &dyn ModelProvider = &provider;
    let result = poll_once(provider_object.stream(request));
    let Err(error) = result else {
        panic!("expected the default stream implementation to fail");
    };
    assert_eq!(error.kind(), ErrorKind::Unavailable);
}

fn assert_send_sync<T: Send + Sync + ?Sized>() {}

fn poll_once<'a, T>(future: base::BoxFuture<'a, T>) -> T {
    let mut future = future;
    let mut context = Context::from_waker(Waker::noop());
    match Future::poll(Pin::as_mut(&mut future), &mut context) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("fake provider future was pending"),
    }
}

struct SuccessfulProvider;

impl ModelProvider for SuccessfulProvider {
    fn complete<'a>(
        &'a self,
        request: ChatRequest,
    ) -> base::BoxFuture<'a, Result<ChatOutcome, Error>> {
        Box::pin(async move {
            let _ = request.into_content();
            ChatResponse::try_new("completed").map(ChatOutcome::Message)
        })
    }
}

struct FailingProvider;

impl ModelProvider for FailingProvider {
    fn complete<'a>(
        &'a self,
        _request: ChatRequest,
    ) -> base::BoxFuture<'a, Result<ChatOutcome, Error>> {
        Box::pin(async {
            Err(agent_err!(
                RequestFailed,
                "provider request failed",
                UpstreamFailure,
            ))
        })
    }
}

#[derive(Debug)]
struct UpstreamFailure;

impl fmt::Display for UpstreamFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("upstream failed")
    }
}

impl StdError for UpstreamFailure {}
