//! Log capture. Alone in this binary: tracing caches callsite interest process-wide.
#![allow(
    clippy::unwrap_used,
    clippy::unwrap_in_result,
    reason = "test assertions and fixtures"
)]
use agent::{
    ChatMessage, ChatRequest, ChatRequestParts, ModelCallRef, ModelProvider,
    re_exports::CancellationToken,
};
use futures_util::StreamExt;
use hn_code_agent_openrouter::{OpenRouterConfig, OpenRouterProvider};
use httpmock::{Method::POST, MockServer};
use id_base::TurnId;
use std::{
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

const SECRET: &str = "sk-or-v1-very-secret-key";
const PATH: &str = "/api/v1/chat/completions";
const BODY: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl io::Write for LogBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

async fn run(status: u16, body: &str, request: ChatRequest) {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(POST).path(PATH);
            then.status(status).body(body);
        })
        .await;
    let config = OpenRouterConfig::try_new(SECRET, "a/model")
        .unwrap()
        .with_base_url(format!("{}/api/v1", server.base_url()))
        .unwrap();
    let provider = OpenRouterProvider::new(config).unwrap();
    let stream = provider.stream(request, CancellationToken::new());
    let collected = tokio::time::timeout(Duration::from_secs(5), stream.collect::<Vec<_>>());
    let _items = collected.await.unwrap();
}

#[tokio::test]
async fn logs_at_every_level_never_contain_the_key() {
    let logs = LogBuffer::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let request = ChatRequest::try_new(ChatRequestParts {
        call: ModelCallRef::new(TurnId::random().unwrap(), 1),
        system: None,
        messages: vec![ChatMessage::User {
            text: "hello".to_owned(),
        }],
        tools: Vec::new(),
    })
    .unwrap();
    let turn_id = request.call().turn_id();
    run(200, BODY, request.clone()).await;
    run(401, "{}", request).await;
    let logs = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    assert!(logs.contains(&turn_id.to_string()), "call is correlated");
    assert!(!logs.contains(SECRET));
}
