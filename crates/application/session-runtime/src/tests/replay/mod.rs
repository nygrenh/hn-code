//! Served route, cost and replay state of a model call: placement, durability and
//! replay into the next round.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use agent::{
    ChatMessage, ChatRequest, Effect, EffectSet, FinishReason, ModelEvent, ReplayFormat,
    ReplayState, ServedModel, ServedProvider, TokenUsage, re_exports::PicoUsd,
};
use base::BoxFuture;
use session::{
    ModelCallCompleted, SessionEvent, TurnEnd,
    re_exports::{BlobRef, FailureClass, MediaType, REPLAY_MEDIA_TYPE, ReplayBody},
};
use work_queue::ItemState;

use super::fixtures::{
    Act, FakeTool, Harness, Step, config, enqueue, events, finished, text_round, tool_round,
};
use crate::SessionBlobs;

const FORMAT: ReplayFormat = ReplayFormat::OpenRouterReasoningDetailsV1;

fn details(text_bytes: usize) -> String {
    format!(
        r#"[{{"type":"reasoning.text","text":"{}","index":0}}]"#,
        "r".repeat(text_bytes)
    )
}

/// A tool round that reports its route, replay state and cost.
fn replay_round(json: &str) -> Vec<Step> {
    let mut steps = vec![
        Step::Event(ModelEvent::Served {
            model: ServedModel::try_new("anthropic/claude").expect("model"),
            provider: Some(ServedProvider::try_new("Anthropic").expect("provider")),
        }),
        Step::Event(ModelEvent::ReplayState(
            ReplayState::try_new(FORMAT, json).expect("state"),
        )),
    ];
    let mut call = tool_round("c1", "read", "{}");
    let finish = call.pop().expect("finish step");
    steps.extend(call);
    steps.push(Step::Event(ModelEvent::Usage(TokenUsage {
        input: 10,
        output: 5,
        cost: Some(PicoUsd::from_pico(4_200)),
        ..TokenUsage::default()
    })));
    steps.push(finish);
    steps
}

fn completed_calls(events: &[SessionEvent]) -> Vec<&ModelCallCompleted> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ModelCallCompleted(call) => Some(&**call),
            _ => None,
        })
        .collect()
}

/// The second request; the first was the tool round.
fn second_request(harness: &Harness) -> ChatRequest {
    let requests = harness.provider.requests.lock().expect("lock").clone();
    assert_eq!(requests.len(), 2, "a tool round, then the answer");
    requests.get(1).cloned().expect("second request")
}

fn replay_of(request: &ChatRequest) -> Option<ReplayState> {
    request
        .messages()
        .iter()
        .find_map(|message| match message {
            ChatMessage::Assistant { replay, .. } => Some(replay.clone()),
            _ => None,
        })
        .flatten()
}

async fn run_turn(harness: &mut Harness) -> Vec<SessionEvent> {
    harness.with_tools(vec![Arc::new(FakeTool::new(
        "read",
        EffectSet::from(Effect::ReadWorkspace),
        Act::Reply,
    ))]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "think").await;
    harness.wait_item(item, ItemState::is_terminal).await;
    events(&handle).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_small_replay_state_is_stored_inline_with_route_and_cost() {
    let json = details(64);
    let scripts = vec![replay_round(&json), text_round("done")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let events = run_turn(&mut harness).await;
    let calls = completed_calls(&events);
    let first = calls.first().expect("the tool round completed");
    assert_eq!(
        first.served_model.as_ref().map(|model| model.as_str()),
        Some("anthropic/claude")
    );
    assert_eq!(
        first.served_provider.as_ref().map(|name| name.as_str()),
        Some("Anthropic")
    );
    assert_eq!(first.usage.cost, Some(PicoUsd::from_pico(4_200)));
    let replay = first.replay.as_ref().expect("replay state");
    assert_eq!(replay.format.as_str(), FORMAT.as_str());
    assert!(matches!(&replay.body, ReplayBody::Inline(text) if text.as_str() == json));
    assert_eq!(
        replay_of(&second_request(&harness)).map(ReplayState::into_json),
        Some(json)
    );
    let ends = finished(&events);
    assert_eq!(
        ends.first().expect("finished").usage.cost,
        Some(PicoUsd::from_pico(4_200))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_replay_state_is_a_json_blob_replayed_whole() {
    let json = details(40 * 1024);
    let scripts = vec![replay_round(&json), text_round("done")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let events = run_turn(&mut harness).await;
    let calls = completed_calls(&events);
    let replay = calls
        .first()
        .expect("a completed call")
        .replay
        .as_ref()
        .expect("replay state");
    let ReplayBody::Blob(blob) = &replay.body else {
        panic!("expected a blob, got {:?}", replay.body);
    };
    assert_eq!(blob.media_type.as_str(), REPLAY_MEDIA_TYPE);
    assert_eq!(blob.size, json.len() as u64);
    let reader = harness.reader().await;
    assert!(reader.blob_authorised(blob.digest).await.expect("read"));
    assert_eq!(
        replay_of(&second_request(&harness)).map(ReplayState::into_json),
        Some(json)
    );
}

/// The actor's blob port, except that replay blobs fail to write.
struct NoJsonBlobs(Arc<dyn SessionBlobs>);

impl SessionBlobs for NoJsonBlobs {
    fn put(&self, media_type: MediaType, bytes: Vec<u8>) -> BoxFuture<'_, Result<BlobRef, Error>> {
        if media_type.as_str() == REPLAY_MEDIA_TYPE {
            return Box::pin(async {
                Err(session_runtime_err!(
                    Blob,
                    "blob write failed",
                    std::io::Error::other("disk full")
                ))
            });
        }
        self.0.put(media_type, bytes)
    }

    fn read_prefix(
        &self,
        blob: &BlobRef,
        max_bytes: usize,
    ) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>> {
        self.0.read_prefix(blob, max_bytes)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_replay_blob_write_fails_the_turn_without_committing_the_round() {
    let json = details(40 * 1024);
    let scripts = vec![replay_round(&json), text_round("done")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.blobs = Some(Arc::new(NoJsonBlobs(harness.blob_port())));
    let events = run_turn(&mut harness).await;
    assert!(
        completed_calls(&events)
            .iter()
            .all(|call| call.replay.is_none()
                && call.status != session::re_exports::ModelCallStatus::Ok),
        "the round with replay state never committed"
    );
    assert!(matches!(
        finished(&events)[..],
        [end] if matches!(end.end, TurnEnd::Failed { class: FailureClass::Internal, .. })
    ));
    assert_eq!(harness.provider.calls(), 1, "no round after the failure");
    assert!(harness.resources.all_released());
}
