//! A chat-completions server that plays scripted replies and keeps what it was asked.
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use httpmock::{HttpMockRequest, HttpMockResponse, Method::POST, MockServer};
use serde_json::{Value, json};

/// The text of the last round of every turn.
pub(crate) const DONE: &str = "All done.";

#[derive(Default)]
struct State {
    replies: Mutex<VecDeque<(String, String)>>,
    requests: Mutex<Vec<Value>>,
}

pub(crate) struct Provider {
    server: MockServer,
    state: Arc<State>,
}

impl Provider {
    pub(crate) async fn start() -> Self {
        let server = MockServer::start_async().await;
        let state = Arc::new(State::default());
        let played = Arc::clone(&state);
        server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/chat/completions");
                then.respond_with(move |request| played.reply(request));
            })
            .await;
        Self { server, state }
    }

    pub(crate) fn base_url(&self) -> String {
        self.server.base_url()
    }

    /// Makes a later round call `tool` with `args`; without one a round says [`DONE`].
    pub(crate) fn call(&self, tool: &str, args: &Value) {
        let call = (tool.to_owned(), args.to_string());
        self.state.replies.lock().unwrap().push_back(call);
    }

    pub(crate) fn script(&self, code: &str) {
        self.call("run_script", &json!({ "code": code }));
    }

    /// The body of the newest request.
    pub(crate) fn last_request(&self) -> Value {
        let requests = self.state.requests.lock().unwrap();
        requests.last().expect("the model was asked").clone()
    }

    /// What the model was told about its newest tool call.
    pub(crate) fn last_result(&self) -> String {
        let request = self.last_request();
        let messages = request["messages"].as_array().unwrap();
        let result = messages.iter().rfind(|message| message["role"] == "tool");
        let result = result.unwrap_or_else(|| panic!("no tool result in {request}"));
        result["content"].as_str().unwrap().to_owned()
    }
}

impl State {
    fn reply(&self, request: &HttpMockRequest) -> HttpMockResponse {
        let body: Value = serde_json::from_slice(&request.body_vec()).unwrap();
        self.requests.lock().unwrap().push(body);
        let next = self.replies.lock().unwrap().pop_front();
        let (delta, finish) = match next {
            Some((name, arguments)) => {
                let id = format!("call_{}", self.requests.lock().unwrap().len());
                let call = json!({ "index": 0, "id": id, "type": "function",
                    "function": { "name": name, "arguments": arguments } });
                (
                    json!({ "role": "assistant", "tool_calls": [call] }),
                    "tool_calls",
                )
            }
            None => (json!({ "role": "assistant", "content": DONE }), "stop"),
        };
        let first = json!({ "choices": [{ "index": 0, "delta": delta }] });
        let last = json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": finish }] });
        HttpMockResponse::builder()
            .status(200)
            .header("content-type", "text/event-stream")
            .body(format!("data: {first}\n\ndata: {last}\n\ndata: [DONE]\n\n"))
            .build()
    }
}
