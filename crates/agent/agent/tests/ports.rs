//! Public contract of the provider and tool ports.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::get_unwrap,
    clippy::panic,
    clippy::assertions_on_result_states,
    reason = "test assertions and fixtures"
)]
use exec::NoProgress;
use folder::{FileLimits, LocalWorkspaceHandle, ReadWindow, WorkspacePath};
use futures_util::{StreamExt, stream};
use hn_code_agent::{
    re_exports::{
        BlobDigest, BlockingPool, BoxFuture, BoxStream, CancellationToken, CommandExecutor,
        OutputSpool, OutputStream, PicoUsd, SessionId, ToolCallId, TurnId,
    },
    *,
};
use proptest::prelude::*;
use runtime_base::BlockingPoolLimits;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

fn call() -> ModelCallRef {
    ModelCallRef::new(TurnId::random().unwrap(), 1)
}

fn user(text: &str) -> ChatMessage {
    ChatMessage::User {
        text: text.to_owned(),
    }
}

fn id(text: &str) -> ProviderCallId {
    ProviderCallId::try_new(text).unwrap()
}

fn tool_call(call_id: &str) -> ToolCallRequest {
    ToolCallRequest::new(
        id(call_id),
        ToolName::try_new("read_file").unwrap(),
        ToolArgs::try_new("{}").unwrap(),
    )
}

fn assistant_calls(ids: &[&str]) -> ChatMessage {
    ChatMessage::Assistant {
        blocks: Vec::new(),
        tool_calls: ids.iter().map(|call_id| tool_call(call_id)).collect(),
        replay: None,
    }
}

fn result(call_id: &str) -> ChatMessage {
    ChatMessage::ToolResult {
        call_id: id(call_id),
        content: String::new(),
    }
}

fn request(messages: Vec<ChatMessage>) -> Result<ChatRequest, Error> {
    ChatRequest::try_new(ChatRequestParts {
        call: call(),
        system: None,
        messages,
        tools: Vec::new(),
    })
}

fn descriptor(name: &str) -> ToolDescriptor {
    ToolDescriptor::try_new(
        ToolName::try_new(name).unwrap(),
        "reads a file",
        r#"{"type":"object"}"#,
        Effect::ReadWorkspace.into(),
        ToolDeadlines::try_new(Duration::from_secs(1), Duration::from_secs(2)).unwrap(),
        OutputKind::Text,
    )
    .unwrap()
}

struct EchoProvider;

impl ModelProvider for EchoProvider {
    fn stream<'a>(
        &'a self,
        _request: ChatRequest,
        _cancel: CancellationToken,
    ) -> BoxStream<'a, Result<ModelEvent, Error>> {
        Box::pin(stream::iter([Ok(ModelEvent::Finish {
            reason: FinishReason::EndTurn,
        })]))
    }

    fn capabilities(&self) -> ProviderCaps {
        ProviderCaps {
            tool_calls: false,
            thinking: false,
            reasoning_replay: ReasoningReplay::NotRequired,
            replay_format: None,
        }
    }
}

struct FakeTool(ToolDescriptor);

impl Tool for FakeTool {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.0
    }

    fn invoke<'a>(
        &'a self,
        context: ToolContext<'a>,
        args: ToolArgs,
    ) -> BoxFuture<'a, Result<ToolOutcome, Error>> {
        Box::pin(async move {
            context
                .progress()
                .output(OutputStream::Stdout, args.as_str().as_bytes());
            let workspace = Arc::clone(context.workspace());
            let bytes = context
                .blocking()
                .run("fake_read", move || {
                    let path = WorkspacePath::new("a").unwrap();
                    workspace
                        .read(&path, ReadWindow::head(8))
                        .unwrap()
                        .into_bytes()
                })
                .await
                .unwrap();
            let blob = context.blobs().put("text/plain", bytes).await?;
            Ok(ToolOutcome::new(ToolStatus::Ok, "done").with_output(blob))
        })
    }

    fn policy_subject(&self, args: &ToolArgs) -> PolicySubject {
        PolicySubject::from_paths(vec![args.as_str().to_owned()])
    }
}

struct FakePorts;

impl BlobSink for FakePorts {
    fn put<'a>(
        &'a self,
        media_type: &'a str,
        bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<BlobRef, Error>> {
        Box::pin(
            async move { BlobRef::try_new(BlobDigest::of(&bytes), bytes.len() as u64, media_type) },
        )
    }
}

impl OutputSpool for FakePorts {
    fn append(&self, _chunk: Vec<u8>) -> BoxFuture<'_, Result<(), exec::Error>> {
        Box::pin(async { Ok(()) })
    }

    fn publish(&self) -> BoxFuture<'_, Result<exec::SpooledOutput, exec::Error>> {
        Box::pin(async { Ok(exec::SpooledOutput::new(BlobDigest::of(b""), 0, false)) })
    }
}

impl CommandExecutor for FakePorts {
    fn execute<'a>(
        &'a self,
        _root: &'a Path,
        _request: exec::CommandRequest,
        _io: exec::ExecutionIo<'a>,
    ) -> BoxFuture<'a, Result<exec::CommandResult, exec::Error>> {
        Box::pin(async { Err(exec::Error::new(exec::ErrorKind::Unsupported, "fake")) })
    }
}

/// A temporary workspace root holding `a`, removed on drop.
struct TempRoot(PathBuf);

impl TempRoot {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "hn-code-agent-ports-{}-{:?}",
            std::process::id(),
            SessionId::random().unwrap()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a"), b"bytes").unwrap();
        Self(root)
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _cleanup = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn model_provider_is_usable_as_a_trait_object() {
    let provider: Arc<dyn ModelProvider> = Arc::new(EchoProvider);
    let request = request(vec![user("hello")]).unwrap();
    let events: Vec<_> = provider
        .stream(request, CancellationToken::new())
        .collect()
        .await;
    assert!(!provider.capabilities().tool_calls);
    assert!(matches!(
        events.as_slice(),
        [Ok(ModelEvent::Finish {
            reason: FinishReason::EndTurn
        })]
    ));
}

#[tokio::test]
async fn registry_dispatches_a_tool_through_its_context_ports() {
    let registry =
        StaticToolRegistry::try_new(vec![Arc::new(FakeTool(descriptor("read_file")))]).unwrap();
    let registry: &dyn ToolRegistry = &registry;
    assert_eq!(registry.descriptors().len(), 1);
    assert!(registry.get("write_file").is_none());
    let root = TempRoot::new();
    let fakes = FakePorts;
    let pool = BlockingPool::new(
        BlockingPoolLimits::new(std::num::NonZeroUsize::new(1).unwrap(), 1).unwrap(),
    );
    let ledger = OperationLedger::new();
    let ports = ToolPorts {
        workspace: Arc::new(LocalWorkspaceHandle::open(&root.0, FileLimits::DEFAULT).unwrap()),
        blocking: &pool,
        executor: &fakes,
        blobs: &fakes,
        operations: &ledger,
        ledger: None,
        scratch: None,
    };
    let context = ToolContext::new(
        SessionId::random().unwrap(),
        ToolCallId::random().unwrap(),
        ports,
        &fakes,
        &NoProgress,
        CancellationToken::new(),
        Instant::now() + Duration::from_secs(1),
    );
    let tool = registry.get("read_file").unwrap();
    let args = ToolArgs::try_new("src/a.rs").unwrap();
    assert_eq!(tool.policy_subject(&args).paths(), ["src/a.rs"]);
    assert_eq!(tool.requested_deadline(&args), None);
    let outcome = tool.invoke(context, args).await.unwrap();
    assert_eq!(outcome.status(), &ToolStatus::Ok);
    assert_eq!(outcome.output().unwrap().size(), 5);
}

#[test]
fn default_policy_subject_is_opaque_and_debug_hides_arguments() {
    struct Plain(ToolDescriptor);
    impl Tool for Plain {
        fn descriptor(&self) -> &ToolDescriptor {
            &self.0
        }

        fn invoke<'a>(
            &'a self,
            _context: ToolContext<'a>,
            _args: ToolArgs,
        ) -> BoxFuture<'a, Result<ToolOutcome, Error>> {
            Box::pin(async { Ok(ToolOutcome::new(ToolStatus::Ok, "")) })
        }
    }
    let tool = Plain(descriptor("plain"));
    let args = ToolArgs::try_new(r#"{"secret":"x"}"#).unwrap();
    assert_eq!(tool.policy_subject(&args), PolicySubject::opaque());
    assert_eq!(tool.requested_deadline(&args), None);
    let subject = PolicySubject::from_argv(vec!["curl".into(), "token-123".into()]);
    assert_eq!(subject.argv().map(<[String]>::len), Some(2));
    assert!(!format!("{subject:?}").contains("token-123"));
}

#[test]
fn registry_rejects_two_tools_with_one_name() {
    let error = StaticToolRegistry::try_new(vec![
        Arc::new(FakeTool(descriptor("same"))),
        Arc::new(FakeTool(descriptor("same"))),
    ])
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
}

#[test]
fn empty_registry_has_no_tools() {
    let registry = StaticToolRegistry::empty();
    assert!(registry.descriptors().is_empty());
    assert!(registry.get("read_file").is_none());
}

#[test]
fn effect_bits_match_the_stored_registry() {
    let bits: Vec<u32> = Effect::ALL
        .into_iter()
        .map(|effect| EffectSet::from(effect).bits())
        .collect();
    assert_eq!(bits, [1, 2, 4, 8, 16, 32]);
}

#[test]
fn effect_set_contains_only_what_was_added() {
    let set: EffectSet = [Effect::RunProcess, Effect::WriteWorkspace]
        .into_iter()
        .collect();
    assert!(set.contains(Effect::RunProcess));
    assert!(!set.contains(Effect::Network));
    assert_eq!(
        set.iter().collect::<Vec<_>>(),
        [Effect::WriteWorkspace, Effect::RunProcess]
    );
    assert_eq!(format!("{set:?}"), "{WriteWorkspace, RunProcess}");
}

#[test]
fn tool_deadlines_reject_zero_and_default_above_max() {
    let second = Duration::from_secs(1);
    assert!(ToolDeadlines::try_new(Duration::ZERO, second).is_err());
    assert!(ToolDeadlines::try_new(second * 2, second).is_err());
    assert!(ToolDeadlines::try_new(second, second).is_ok());
}

#[test]
fn request_without_messages_is_invalid() {
    assert_eq!(
        request(Vec::new()).unwrap_err().kind(),
        ErrorKind::InvalidRequest
    );
}

#[test]
fn empty_user_message_and_empty_assistant_message_are_invalid() {
    assert!(request(vec![user("")]).is_err());
    assert!(request(vec![assistant_calls(&[])]).is_err());
}

#[test]
fn empty_system_prompt_is_invalid() {
    let error = ChatRequest::try_new(ChatRequestParts {
        call: call(),
        system: Some(String::new()),
        messages: vec![user("hello")],
        tools: Vec::new(),
    })
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
}

#[test]
fn tool_results_must_answer_every_pending_call() {
    let valid = request(vec![
        user("go"),
        assistant_calls(&["a", "b"]),
        result("b"),
        result("a"),
        user("steer"),
    ]);
    assert!(valid.is_ok());
    for messages in [
        vec![user("go"), assistant_calls(&["a"])],
        vec![user("go"), assistant_calls(&["a"]), user("too soon")],
        vec![user("go"), result("unknown")],
        vec![
            user("go"),
            assistant_calls(&["a"]),
            result("a"),
            result("a"),
        ],
        vec![user("go"), assistant_calls(&["a", "a"])],
    ] {
        assert_eq!(
            request(messages).unwrap_err().kind(),
            ErrorKind::InvalidRequest
        );
    }
}

#[test]
fn a_provider_may_reuse_a_call_id_in_a_later_round() {
    let messages = vec![
        user("go"),
        assistant_calls(&["a"]),
        result("a"),
        assistant_calls(&["a"]),
        result("a"),
    ];
    assert!(request(messages).is_ok());
}

#[test]
fn duplicate_and_excess_tools_are_invalid() {
    let build = |tools| {
        ChatRequest::try_new(ChatRequestParts {
            call: call(),
            system: None,
            messages: vec![user("hello")],
            tools,
        })
    };
    assert!(build(vec![descriptor("same"), descriptor("same")]).is_err());
    let excess = (0..=MAX_TOOLS_PER_REQUEST)
        .map(|index| descriptor(&format!("tool{index}")))
        .collect();
    assert_eq!(build(excess).unwrap_err().kind(), ErrorKind::InvalidRequest);
}

#[test]
fn oversized_request_is_context_too_large() {
    let text = "x".repeat(MAX_CHAT_REQUEST_BYTES + 1);
    assert_eq!(
        request(vec![user(&text)]).unwrap_err().kind(),
        ErrorKind::ContextTooLarge
    );
}

#[test]
fn request_debug_hides_conversation_text() {
    let request = request(vec![user("my private prompt")]).unwrap();
    assert!(!format!("{request:?}").contains("private"));
    assert!(!format!("{:?}", request.messages()).contains("private"));
    assert_eq!(request.input_bytes(), "my private prompt".len());
}

#[test]
fn tool_args_and_outcome_debug_hide_their_text() {
    let args = ToolArgs::try_new(r#"{"token":"hidden"}"#).unwrap();
    assert!(!format!("{args:?}").contains("hidden"));
    let status = ToolStatus::Error {
        message: "hidden".to_owned(),
    };
    let outcome = ToolOutcome::new(status, "hidden").with_preview("hidden");
    assert!(!format!("{outcome:?}").contains("hidden"));
}

#[test]
fn outcome_cuts_oversized_text_at_a_char_boundary_and_flags_it() {
    let text = "é".repeat(MAX_TOOL_SUMMARY_BYTES);
    let status = ToolStatus::Error {
        message: text.clone(),
    };
    let outcome = ToolOutcome::new(status, text.clone());
    assert!(outcome.truncated());
    assert!(outcome.summary().len() <= MAX_TOOL_SUMMARY_BYTES);
    let ToolStatus::Error { message } = outcome.status() else {
        panic!("status changed");
    };
    assert!(message.len() <= MAX_TOOL_ERROR_MESSAGE_BYTES);
    assert!(outcome.truncated());
    let previewed = ToolOutcome::new(ToolStatus::Ok, "fine").with_preview(text);
    assert!(previewed.truncated());
    assert!(previewed.output_preview().len() <= MAX_TOOL_PREVIEW_BYTES);
}

#[test]
fn outcome_within_bounds_is_not_truncated() {
    let outcome = ToolOutcome::new(ToolStatus::TimedOut, "fine").with_exit_code(3);
    assert!(!outcome.truncated());
    assert_eq!(outcome.exit_code(), Some(3));
    assert!(outcome.with_truncated_output().truncated());
}

fn line(op: LineOp) -> Line {
    Line {
        op,
        text: "line".to_owned(),
    }
}

fn file(path: &str, lines: Vec<Line>) -> FileDiff {
    FileDiff {
        path: path.to_owned(),
        old_path: None,
        change: FileChange::Modified,
        hunks: vec![Hunk {
            old_start: 1,
            old_len: 1,
            new_start: 1,
            new_len: 1,
            lines,
        }],
    }
}

#[test]
fn diff_summary_counts_lines_and_keeps_the_first_files_by_path() {
    let mut files: Vec<FileDiff> = (0..40)
        .rev()
        .map(|index| file(&format!("f{index:02}"), vec![line(LineOp::Insert)]))
        .collect();
    files.push(file(
        "a",
        vec![
            line(LineOp::Context),
            line(LineOp::Delete),
            line(LineOp::Insert),
        ],
    ));
    let summary = DiffSummary::of(&StructuredDiff { files });
    assert_eq!(summary.files_total, 41);
    assert_eq!(summary.files.len(), 32);
    assert_eq!(summary.insertions, 41);
    assert_eq!(summary.deletions, 1);
    assert_eq!(summary.files.first().unwrap().path, "a");
    assert_eq!(summary.files.get(1).unwrap().path, "f00");
}

#[test]
fn outcome_diff_carries_the_computed_summary() {
    let diff = StructuredDiff {
        files: vec![file("a", vec![line(LineOp::Insert)])],
    };
    let outcome = ToolOutcome::new(ToolStatus::Ok, "edited").with_diff(diff.clone());
    let (stored, summary) = outcome.diff().unwrap();
    assert_eq!(stored, &diff);
    assert_eq!(summary, &DiffSummary::of(&diff));
}

#[test]
fn blob_ref_rejects_broken_bounds() {
    let digest = BlobDigest::of(b"x");
    assert!(BlobRef::try_new(digest, 1, "text/plain").is_ok());
    assert_eq!(
        BlobRef::try_new(digest, u64::MAX, "text/plain")
            .unwrap_err()
            .kind(),
        ErrorKind::Blobs
    );
    for bad in [
        "",
        "plain",
        "/x",
        "x/",
        "text/plain; charset=utf-8",
        "text /plain",
        "text/plain/extra",
        "text/pla\u{00ef}n",
    ] {
        assert!(BlobRef::try_new(digest, 1, bad).is_err(), "{bad}");
    }
    assert!(BlobRef::try_new(digest, 1, format!("x/{}", "y".repeat(126))).is_err());
}

#[test]
fn rate_limited_kind_carries_the_retry_hint() {
    let kind = ErrorKind::RateLimited {
        retry_after: Some(Duration::from_secs(3)),
    };
    assert_ne!(kind, ErrorKind::RateLimited { retry_after: None });
}

fn replay(json: &str) -> ReplayState {
    ReplayState::try_new(ReplayFormat::OpenRouterReasoningDetailsV1, json).unwrap()
}

fn text_block(text: String) -> ChatBlock {
    ChatBlock {
        kind: BlockKind::Text,
        text,
    }
}

#[test]
fn replay_format_tag_round_trips_and_unknown_tags_are_rejected() {
    let format = ReplayFormat::OpenRouterReasoningDetailsV1;
    assert_eq!(format.as_str(), "openrouter.reasoning_details.v1");
    assert_eq!(ReplayFormat::try_from(format.as_str()).unwrap(), format);
    for bad in [
        "",
        "openrouter.reasoning_details.v2",
        "OPENROUTER.REASONING_DETAILS.V1",
    ] {
        assert_eq!(
            ReplayFormat::try_from(bad).unwrap_err().kind(),
            ErrorKind::InvalidRequest,
            "{bad}"
        );
    }
}

#[test]
fn replay_state_rejects_empty_and_oversized_bodies() {
    let format = ReplayFormat::OpenRouterReasoningDetailsV1;
    assert_eq!(
        ReplayState::try_new(format, "").unwrap_err().kind(),
        ErrorKind::InvalidRequest
    );
    let over = "x".repeat(MAX_REPLAY_STATE_BYTES + 1);
    assert_eq!(
        ReplayState::try_new(format, over).unwrap_err().kind(),
        ErrorKind::InvalidRequest
    );
    let max = ReplayState::try_new(format, "x".repeat(MAX_REPLAY_STATE_BYTES)).unwrap();
    assert_eq!(max.json().len(), MAX_REPLAY_STATE_BYTES);
    assert_eq!(max.format(), format);
}

#[test]
fn replay_state_debug_hides_its_body() {
    let state = replay(r#"[{"type":"reasoning.encrypted","data":"secret-blob"}]"#);
    let debug = format!("{state:?}");
    assert!(debug.contains("json_bytes"));
    assert!(!debug.contains("secret-blob"));
}

#[test]
fn assistant_replay_counts_toward_the_request_size() {
    let small = ChatMessage::Assistant {
        blocks: vec![text_block("hi".to_owned())],
        tool_calls: Vec::new(),
        replay: Some(replay("[1]")),
    };
    let accepted = request(vec![user("q"), small, user("r")]).unwrap();
    assert_eq!(accepted.input_bytes(), 1 + 2 + 3 + 1);

    // Two text halves fit the bound only without the replay bodies.
    let half = MAX_CHAT_REQUEST_BYTES / 2 - MAX_REPLAY_STATE_BYTES / 2;
    let big = |fill: &str| ChatMessage::Assistant {
        blocks: vec![text_block(fill.repeat(half))],
        tool_calls: Vec::new(),
        replay: Some(replay(&"x".repeat(MAX_REPLAY_STATE_BYTES))),
    };
    let messages = vec![user("q"), big("y"), user("r"), big("z")];
    assert_eq!(
        request(messages).unwrap_err().kind(),
        ErrorKind::ContextTooLarge
    );
}

#[test]
fn assistant_with_only_replay_state_is_empty() {
    let message = ChatMessage::Assistant {
        blocks: Vec::new(),
        tool_calls: Vec::new(),
        replay: Some(replay("[]")),
    };
    assert_eq!(
        request(vec![user("q"), message]).unwrap_err().kind(),
        ErrorKind::InvalidRequest
    );
}

#[test]
fn served_names_reject_empty_control_and_oversized_text() {
    assert_eq!(
        ServedModel::try_new("vendor/model").unwrap().as_str(),
        "vendor/model"
    );
    assert!(ServedModel::try_new("m".repeat(MAX_SERVED_MODEL_BYTES)).is_ok());
    assert!(ServedProvider::try_new("p".repeat(MAX_SERVED_PROVIDER_BYTES)).is_ok());
    for bad in [
        String::new(),
        "a\nb".to_owned(),
        "m".repeat(MAX_SERVED_MODEL_BYTES + 1),
    ] {
        assert_eq!(
            ServedModel::try_new(bad).unwrap_err().kind(),
            ErrorKind::InvalidResponse
        );
    }
    assert_eq!(
        ServedProvider::try_new("p".repeat(MAX_SERVED_PROVIDER_BYTES + 1))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidResponse
    );
}

#[test]
fn token_usage_defaults_to_unreported_cost() {
    let usage = TokenUsage::default();
    assert_eq!(usage.cost, None);
    assert_eq!(usage.upstream_cost, None);
    let billed = TokenUsage {
        cost: Some(PicoUsd::from_pico(42)),
        ..usage
    };
    assert_ne!(billed, usage);
}

#[test]
fn billing_is_its_own_error_kind() {
    assert_ne!(ErrorKind::Billing, ErrorKind::Authentication);
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ReplayState>();
    assert_send_sync::<ServedModel>();
    assert_send_sync::<ServedProvider>();
    assert_send_sync::<TokenUsage>();
};

proptest! {
    #[test]
    fn provider_call_id_within_its_bound_round_trips(text in "[ -~]{1,128}") {
        let call_id = ProviderCallId::try_new(text.clone()).unwrap();
        prop_assert_eq!(call_id.as_str(), text);
    }

    #[test]
    fn provider_call_id_over_its_bound_is_rejected(text in "[ -~]{129,300}") {
        prop_assert_eq!(
            ProviderCallId::try_new(text).unwrap_err().kind(),
            ErrorKind::InvalidRequest
        );
    }

    #[test]
    fn tool_name_over_its_bound_is_rejected(text in "[a-z]{65,100}") {
        prop_assert_eq!(
            ToolName::try_new(text).unwrap_err().kind(),
            ErrorKind::InvalidRequest
        );
    }

    #[test]
    fn outcome_summary_is_a_bounded_prefix(text in ".{0,5000}") {
        let outcome = ToolOutcome::new(ToolStatus::Ok, text.clone());
        prop_assert!(text.starts_with(outcome.summary()));
        prop_assert!(outcome.summary().len() <= MAX_TOOL_SUMMARY_BYTES);
        prop_assert_eq!(outcome.truncated(), text.len() > MAX_TOOL_SUMMARY_BYTES);
    }
}

#[test]
fn an_outcome_keeps_its_evidence_when_its_status_and_summary_change() {
    let outcome = ToolOutcome::new(ToolStatus::Ok, "done").with_preview("printed");
    let changed = outcome
        .with_status(ToolStatus::Error {
            message: "x".repeat(MAX_TOOL_SUMMARY_BYTES * 2),
        })
        .with_summary("why");
    assert_eq!(changed.output_preview(), "printed");
    assert_eq!(changed.summary(), "why");
    assert!(changed.truncated(), "the message was cut");
    assert!(matches!(changed.status(), ToolStatus::Error { message }
        if message.len() <= MAX_TOOL_SUMMARY_BYTES));
}
