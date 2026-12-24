//! Blob user messages and scripts: the model sees their full text, messages up to a fixed limit.

use agent::{ChatMessage, ChatRequest, MAX_SCRIPT_SOURCE_BYTES};
use hn_code_turn_engine::{ContextBudget, Outcome, TurnConfig};
use runtime_base::CancellationToken;
use session::re_exports::{BlobDigest, BlobRef, BoundedText, Content, MediaType, Mode, TurnId};

use crate::fixtures::*;

const PREVIEW: &str = "the preview";

fn long_text(size: usize) -> String {
    (0..size)
        .map(|index| char::from(b"abcdefghijklmnopqrstuvwxyz \n"[index % 28]))
        .collect()
}

/// A port whose current user message is a blob of `body`, served when `stored`.
fn blob_port(body: &str, stored: bool) -> FakePort {
    let port = FakePort::new("unused");
    let digest = BlobDigest::of(body.as_bytes());
    port.edit(|state| {
        if let Some(current) = state.current.as_mut() {
            current.messages[0].content = Content::Blob {
                blob: BlobRef {
                    digest,
                    size: body.len() as u64,
                    media_type: MediaType::new("text/markdown").expect("media type"),
                },
                preview: BoundedText::new(PREVIEW).expect("preview fits"),
            };
        }
        if stored {
            state.blobs.push((digest, body.as_bytes().to_vec()));
        }
    });
    port
}

/// The first user message, without the note of the turn.
fn first_user_text(provider: &FakeProvider) -> String {
    let text: String = provider.requests()[0]
        .messages()
        .iter()
        .find_map(|message| match message {
            ChatMessage::User { text } => Some(text.clone()),
            _ => None,
        })
        .expect("a user message");
    let text = text.strip_prefix(&left_out("")).unwrap_or(&text);
    text.strip_prefix(&opened(""))
        .expect("the mode note")
        .to_owned()
}

#[tokio::test]
async fn a_150_kb_blob_user_message_reaches_the_model_whole() {
    let body = long_text(150 * 1024);
    let port = blob_port(&body, true);
    let provider = FakeProvider::new(vec![text_round("done")]);
    let report = run_default(&provider, Vec::new(), &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(first_user_text(&provider), body);
}

/// The cut depends on the text alone, so the budget cannot change what was already sent.
#[tokio::test]
async fn a_blob_past_the_fixed_limit_is_cut_the_same_whatever_the_budget() {
    const LIMIT: usize = 1024 * 1024;
    let body = long_text(LIMIT + 1);
    for budget in [10_000, 8 * LIMIT as u64] {
        let port = blob_port(&body, true);
        let provider = FakeProvider::new(vec![text_round("done")]);
        let mut spec = spec(Mode::Agent, TurnConfig::default());
        spec.budget = ContextBudget::new(budget);
        run(&provider, Vec::new(), &port, spec, CancellationToken::new()).await;
        let text = first_user_text(&provider);
        let note = format!("\n[truncated: the full content is {} bytes]", body.len());
        let prefix = text.strip_suffix(&note).expect("a truncation note");
        assert_eq!(prefix.len(), LIMIT);
        assert!(body.starts_with(prefix));
        assert_eq!(port.state.lock().unwrap().blob_reads, [LIMIT]);
    }
}

/// Older turns that cannot fit are not read, and leave whole.
#[tokio::test]
async fn blobs_of_turns_past_the_budget_are_not_loaded() {
    let port = FakePort::new("now");
    port.edit(|state| {
        for n in 1..=5_u8 {
            let body = format!("{n}{}", long_text(4_000));
            let digest = BlobDigest::of(body.as_bytes());
            let mut turn = user_turn(TurnId::from_bytes([n + 20; 16]), "");
            turn.messages[0].content = Content::Blob {
                blob: BlobRef {
                    digest,
                    size: body.len() as u64,
                    media_type: MediaType::new("text/plain").expect("media type"),
                },
                preview: BoundedText::new(PREVIEW).expect("preview fits"),
            };
            state.older.push(turn);
            state.blobs.push((digest, body.into_bytes()));
        }
    });
    let provider = FakeProvider::new(vec![text_round("done")]);
    let mut spec = spec(Mode::Agent, TurnConfig::default());
    spec.budget = ContextBudget::new(10_000);
    run(&provider, Vec::new(), &port, spec, CancellationToken::new()).await;
    let request = &provider.requests()[0];
    assert_eq!(
        request.messages().len(),
        3,
        "two older turns and the message"
    );
    assert!(first_user_text(&provider).starts_with('4'));
    assert_eq!(port.state.lock().unwrap().blob_reads.len(), 3);
}

#[tokio::test]
async fn an_unreadable_blob_keeps_its_preview_and_note() {
    let body = long_text(4096);
    let port = blob_port(&body, false);
    let provider = FakeProvider::new(vec![text_round("done")]);
    run_default(&provider, Vec::new(), &port).await;
    assert_eq!(
        first_user_text(&provider),
        format!("{PREVIEW}\n[truncated: the full content is 4096 bytes]")
    );
}

#[tokio::test]
async fn a_failed_blob_read_fails_the_turn_without_a_model_call() {
    let body = long_text(4096);
    let port = blob_port(&body, true);
    port.edit(|state| state.fail_blob = true);
    let provider = FakeProvider::new(vec![text_round("done")]);
    let report = run_default(&provider, Vec::new(), &port).await;
    assert!(matches!(report.outcome, Outcome::Failed { .. }));
    assert!(provider.requests().is_empty());
}

#[tokio::test]
async fn a_blob_is_read_once_per_turn_across_rounds() {
    let body = long_text(8192);
    let port = blob_port(&body, true);
    let provider = FakeProvider::new(vec![tool_round("c1", "read"), text_round("done")]);
    let tool = std::sync::Arc::new(FakeTool::new(
        "read",
        read_effects(),
        std::time::Duration::from_secs(5),
        Behavior::Reply("contents"),
    ));
    run_default(&provider, vec![tool], &port).await;
    assert_eq!(provider.requests().len(), 2);
    assert_eq!(port.state.lock().unwrap().blob_reads.len(), 1);
}

/// The arguments of every call in `request`.
fn sent_args(request: &ChatRequest) -> Vec<String> {
    let mut found = Vec::new();
    for message in request.messages() {
        if let ChatMessage::Assistant { tool_calls, .. } = message {
            found.extend(
                tool_calls
                    .iter()
                    .map(|call| call.arguments().as_str().to_owned()),
            );
        }
    }
    found
}

/// The arguments a [`long_script`] round streams.
fn args_of(steps: &[Step]) -> String {
    steps
        .iter()
        .find_map(|step| match step {
            Step::Event(agent::ModelEvent::ToolArgsDelta { json, .. }) => Some(json.clone()),
            _ => None,
        })
        .expect("arguments")
}

fn long_round(bytes: usize) -> Vec<Step> {
    let mut steps = long_script("c1", bytes);
    steps.push(finish(agent::FinishReason::ToolUse));
    steps
}

#[tokio::test]
async fn a_script_of_the_largest_size_goes_back_exactly_and_is_read_once() {
    let round = long_round(MAX_SCRIPT_SOURCE_BYTES);
    let port = FakePort::new("hi");
    let rounds = vec![round.clone(), tool_round("c2", "ghost"), text_round("done")];
    let provider = FakeProvider::new(rounds);
    let report = run_default(&provider, Vec::new(), &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    let requests = provider.requests();
    assert!(sent_args(&requests[1]) == [args_of(&round)]);
    assert!(sent_args(&requests[2])[0] == args_of(&round));
    assert_eq!(port.state.lock().unwrap().blob_reads.len(), 1);
}

#[tokio::test]
async fn a_script_over_the_limit_is_refused_and_left_out_of_later_requests() {
    let round = long_round(MAX_SCRIPT_SOURCE_BYTES + 1);
    let port = FakePort::new("hi");
    let provider = FakeProvider::new(vec![round, text_round("done")]);
    let report = run_default(&provider, Vec::new(), &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    let request = &provider.requests()[1];
    assert_eq!(
        sent_args(request),
        [r##"{"code":"# refused invocation omitted"}"##]
    );
    let result = request.messages().iter().find_map(|message| match message {
        ChatMessage::ToolResult { content, .. } => Some(content.as_str()),
        _ => None,
    });
    let result = result.expect("a result");
    assert!(
        result.contains("the script is 1048577 bytes; the limit is 1048576 bytes. Write a large"),
        "{result}"
    );
    assert!(port.state.lock().unwrap().blob_reads.is_empty());
}

#[tokio::test]
async fn a_script_whose_blob_is_gone_is_a_comment_and_the_turn_goes_on() {
    let port = FakePort::new("hi");
    let provider = FakeProvider::new(vec![long_round(40_000), text_round("done")]);
    run_default(&provider, Vec::new(), &port).await;
    port.edit(|state| {
        state.blobs.clear();
        let mut old = state.current.take().expect("the turn");
        old.turn.turn_id = TurnId::from_bytes([3; 16]);
        old.turn.state = session::TurnState::Completed;
        state.older.push(old);
        state.current = Some(user_turn(TURN, "next"));
    });
    let provider = FakeProvider::new(vec![text_round("done")]);
    let report = run_default(&provider, Vec::new(), &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(
        sent_args(&provider.requests()[0]),
        [r##"{"code":"# this script ran, but its stored text could not be read"}"##]
    );
}

#[tokio::test]
async fn a_failed_read_of_a_script_fails_the_turn() {
    let port = FakePort::new("hi");
    port.edit(|state| state.fail_blob = true);
    let provider = FakeProvider::new(vec![long_round(40_000), text_round("done")]);
    let report = run_default(&provider, Vec::new(), &port).await;
    assert!(matches!(report.outcome, Outcome::Failed { .. }));
    assert_eq!(provider.requests().len(), 1);
}
