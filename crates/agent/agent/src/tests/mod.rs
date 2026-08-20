use crate::prelude::*;

use std::{
    error::Error as StdError,
    fmt,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Waker},
};

#[test]
fn constructors_validate_empty_whitespace_and_utf8_byte_limits() {
    let request_id = RequestId::new().unwrap();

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
    let request_id = RequestId::new().unwrap();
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
    let request_id = RequestId::new().unwrap();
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
    let request_id = RequestId::new().unwrap();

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
    assert_send_sync::<dyn ModelProvider>();
    assert_send_sync::<Arc<dyn ModelProvider>>();

    let provider = SuccessfulProvider;
    let request = ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap();
    let provider_object: &dyn ModelProvider = &provider;
    let response = poll_once(provider_object.complete(request)).unwrap();
    assert_eq!(response.content(), "completed");

    let provider: Arc<dyn ModelProvider> = Arc::new(SuccessfulProvider);
    let request = ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap();
    let response = poll_once(provider.complete(request)).unwrap();
    assert_eq!(response.content(), "completed");
}

#[test]
fn fake_provider_returns_success_and_source_bearing_semantic_failure() {
    let success = SuccessfulProvider;
    let request = ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap();
    let response = poll_once(success.complete(request)).unwrap();
    assert_eq!(response.into_content(), "completed");

    let failure = FailingProvider;
    let request = ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap();
    let error = poll_once(failure.complete(request)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::RequestFailed);
    assert_eq!(error.to_string(), "provider request failed");
    assert_eq!(
        error.source().expect("source").to_string(),
        "upstream failed"
    );
}

#[test]
fn default_stream_is_unavailable_and_performs_no_io() {
    let provider = SuccessfulProvider;
    let request = ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap();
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
    ) -> base::BoxFuture<'a, Result<ChatResponse, Error>> {
        Box::pin(async move {
            let _ = request.into_content();
            ChatResponse::try_new("completed")
        })
    }
}

struct FailingProvider;

impl ModelProvider for FailingProvider {
    fn complete<'a>(
        &'a self,
        _request: ChatRequest,
    ) -> base::BoxFuture<'a, Result<ChatResponse, Error>> {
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
