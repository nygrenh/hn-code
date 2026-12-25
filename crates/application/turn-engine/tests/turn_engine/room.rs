//! Summaries a turn writes before a request, and what ends it when they do not help.

use std::time::Duration;

use agent::{ChatMessage, ChatRequest};
use hn_code_turn_engine::{
    ContextBudget, OpeningSummary, OtherWriter, Outcome, SummaryError, SummaryStart, SummaryText,
    TurnConfig, TurnFact, TurnPorts, TurnReport, TurnSpec, WindowSource, run_turn,
};
use runtime_base::CancellationToken;
use session::{
    Anchor, AutoHold, BranchTurn, ModelChoice, SummaryFailure, SummaryMethod, TurnState,
    re_exports::{
        BlobDigest, BlobRef, BoundedText, Content, FailureClass, ItemId, MediaType, MessageId,
        Mode, ProfileId, SummaryChoiceId, TurnId,
    },
};

use crate::{fixtures::*, stubs::Ports, summary::GOOD};

const TEXT: event_records::BlockKind = event_records::BlockKind::Text;
const OLD: TurnId = TurnId::from_bytes([1; 16]);
const STEER: ItemId = ItemId::from_bytes([9; 16]);
const CHOICE: SummaryChoiceId = SummaryChoiceId::from_bytes([4; 16]);

/// A window of 32 768 tokens: 28 672 for the request, a summary due at 25 088.
fn window() -> ContextBudget {
    ContextBudget::of_window(32_768, WindowSource::User, 28_672)
}

/// A finished turn of `rounds` replies with 1 000 assumed tokens each.
fn old(rounds: u32) -> BranchTurn {
    let mut turn = user_turn(OLD, "tidy up");
    turn.messages[0].message_id = MessageId::from_bytes([1; 16]);
    turn.turn.state = TurnState::Completed;
    for round in 1..=rounds {
        let reply = "x".repeat(3_000);
        turn.blocks.push(block(OLD, round, 0, TEXT, &reply));
    }
    turn
}

struct Setting {
    port: FakePort,
    provider: FakeProvider,
    spec: TurnSpec,
    cancel: CancellationToken,
}

impl Setting {
    /// The message "go on" after `rounds` replies.
    fn new(rounds: u32, scripts: Vec<Vec<Step>>) -> Self {
        let port = FakePort::new("go on");
        port.edit(|state| state.older.push(old(rounds)));
        let mut spec = spec(Mode::Agent, TurnConfig::default());
        spec.budget = window();
        Self {
            port,
            provider: FakeProvider::new(scripts),
            spec,
            cancel: CancellationToken::new(),
        }
    }

    async fn run(&self) -> TurnReport {
        self.run_with(None).await
    }

    async fn run_with(&self, opening: Option<OpeningSummary<'_>>) -> TurnReport {
        let registry = composition(Vec::new());
        let tool_ports = Ports::new();
        let ports = TurnPorts {
            provider: &self.provider,
            tools: &registry,
            tool_ports: tool_ports.tool_ports(),
            port: &self.port,
            opening,
        };
        run_turn(self.spec.clone(), ports, self.cancel.clone()).await
    }

    fn requests(&self) -> Vec<ChatRequest> {
        self.provider.requests()
    }

    fn starts(&self) -> Vec<SummaryStart> {
        let facts = self.port.facts();
        let starts = facts.into_iter().filter_map(|fact| match fact {
            TurnFact::SummaryStarted(start) => Some(start),
            _ => None,
        });
        starts.collect()
    }

    fn ends(&self) -> Vec<Result<SummaryText, SummaryError>> {
        let facts = self.port.facts();
        let ends = facts.into_iter().filter_map(|fact| match fact {
            TurnFact::SummaryEnded { result, .. } => Some(*result),
            _ => None,
        });
        ends.collect()
    }

    /// The facts by name, without those of blocks.
    fn order(&self) -> Vec<&'static str> {
        let facts = self.port.facts();
        let names = facts.iter().filter_map(|fact| match fact {
            TurnFact::RoundStarted { .. } => Some("round"),
            TurnFact::RoundCompleted { .. } => Some("round end"),
            TurnFact::RoundAdmissionClosed { .. } => Some("closed"),
            TurnFact::SummaryStarted(_) => Some("summary"),
            TurnFact::SummaryEnded { .. } => Some("summary end"),
            _ => None,
        });
        names.collect()
    }
}

fn refuse() -> Vec<Step> {
    vec![Step::Fail(agent::ErrorKind::ContextTooLarge)]
}

fn limited() -> Vec<Step> {
    vec![Step::Fail(agent::ErrorKind::RateLimited {
        retry_after: None,
    })]
}

fn user(request: &ChatRequest, index: usize) -> &str {
    match &request.messages()[index] {
        ChatMessage::User { text } => text,
        other => panic!("a user message, got {other:?}"),
    }
}

fn failure(report: &TurnReport) -> (FailureClass, String) {
    match &report.outcome {
        Outcome::Failed { failure, .. } => (failure.class, failure.message.as_str().to_owned()),
        other => panic!("a failure, got {other:?}"),
    }
}

fn completed(report: &TurnReport) {
    assert!(
        matches!(report.outcome, Outcome::Completed { .. }),
        "{report:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_due_summary_is_written_before_the_request() {
    let setting = Setting::new(26, vec![text_round(GOOD), text_round("done")]);
    completed(&setting.run().await);
    assert_eq!(
        setting.order(),
        ["summary", "summary end", "round", "round end"]
    );
    let start = setting.starts().remove(0);
    assert!(!start.refused && start.writer.is_none() && start.choice.is_none());
    assert!(start.tokens_before > 25_088, "{start:?}");
    let written = setting.ends().remove(0).expect("a summary");
    assert_eq!(written.method, SummaryMethod::Whole);
    assert!(matches!(written.anchor, Anchor::Round { turn: OLD, round } if round.get() > 20));

    let requests = setting.requests();
    let (summary, next) = (&requests[0], &requests[1]);
    let asked = user(summary, summary.messages().len() - 1);
    assert!(asked.starts_with("Do not continue the task."), "{asked}");
    let sees_message = |request: &ChatRequest| {
        let mut texts = request.messages().iter();
        texts.any(|text| matches!(text, ChatMessage::User { text } if text.ends_with("go on")))
    };
    assert!(!sees_message(summary), "it is not answered yet");
    assert!(sees_message(next));
    assert!(user(next, 0).contains("the earlier conversation was summarised"));
    assert!(next.input_bytes() < summary.input_bytes() / 2);
}

#[tokio::test(start_paused = true)]
async fn below_the_trigger_nothing_is_written() {
    let setting = Setting::new(24, vec![text_round("done")]);
    completed(&setting.run().await);
    assert_eq!(setting.order(), ["round", "round end"]);
    assert!(user(&setting.requests()[0], 0).ends_with("tidy up"));
}

#[tokio::test(start_paused = true)]
async fn a_long_turn_is_summarised_between_its_rounds() {
    let mut call = vec![start(0), delta(0, &"y".repeat(6_000))];
    call.extend(tool_round("c1", "ghost"));
    let setting = Setting::new(24, vec![call, text_round(GOOD), text_round("done")]);
    completed(&setting.run().await);
    let expected = [
        "round",
        "round end",
        "closed",
        "summary",
        "summary end",
        "round",
        "round end",
    ];
    assert_eq!(setting.order(), expected);
    let requests = setting.requests();
    let (first, summary) = (requests[0].messages(), requests[1].messages());
    assert!(summary.starts_with(first), "the cached start is reused");
    assert_eq!(requests[0].system(), requests[1].system());
    let kept = requests[2].messages();
    assert!(kept.ends_with(&summary[first.len()..summary.len() - 1]));
}

#[tokio::test(start_paused = true)]
async fn an_undone_summary_waits_until_the_window_is_full() {
    for (rounds, summaries) in [(26, 0), (30, 1)] {
        let scripts = match summaries {
            0 => vec![text_round("done")],
            _ => vec![text_round(GOOD), text_round("done")],
        };
        let setting = Setting::new(rounds, scripts);
        setting.port.edit(|state| {
            let turn = state.current.as_mut().expect("a turn");
            turn.turn.exit.hold = AutoHold::UntilFull;
        });
        completed(&setting.run().await);
        assert_eq!(setting.starts().len(), summaries, "{rounds}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_failed_summary_with_room_left_does_not_stop_the_turn_or_run_again_at_once() {
    let setting = Setting::new(
        26,
        vec![limited(), tool_round("c1", "ghost"), text_round("done")],
    );
    completed(&setting.run().await);
    let ends = setting.ends();
    assert_eq!(ends.len(), 1, "one attempt for both rounds");
    let error = ends[0].as_ref().expect_err("no summary");
    let class = SummaryFailure::Model(FailureClass::ProviderRateLimited);
    assert_eq!(error.failure, class);
    assert_eq!(setting.requests().len(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_failed_summary_without_room_ends_the_turn() {
    let setting = Setting::new(30, vec![limited()]);
    let expected = "The conversation is full and could not be summarised.";
    assert_eq!(
        failure(&setting.run().await),
        (FailureClass::SummaryFailed, expected.to_owned())
    );
    assert_eq!(setting.order(), ["summary", "summary end"]);
}

#[tokio::test(start_paused = true)]
async fn what_a_summary_cannot_help_ends_the_turn_before_any_request() {
    let long = "m".repeat(90_000);
    let alone = "This message alone is larger than the model can read. Save it as a file in the \
                 project and mention the file.";
    let small = "This model's space is too small for this work.";
    let message = Setting::new(3, Vec::new());
    message.port.edit(|state| {
        let digest = BlobDigest::of(long.as_bytes());
        let blob = BlobRef {
            digest,
            size: long.len() as u64,
            media_type: MediaType::new("text/plain").expect("media type"),
        };
        let current = state.current.as_mut().expect("a turn");
        current.messages[0].content = Content::Blob {
            blob,
            preview: BoundedText::new("m").expect("fits"),
        };
        state.blobs = vec![(digest, long.clone().into_bytes())];
    });
    let mut work = Setting::new(3, Vec::new());
    work.spec.system = Some(long.clone());
    let mut unknown = Setting::new(3, Vec::new());
    unknown.spec.budget = ContextBudget::assumed(1_000);
    let advice = format!("{small} Its context window is not known. Set its size in the profile.");
    work.spec.switched = true;
    for (setting, expected) in [(message, alone), (work, small), (unknown, &advice)] {
        let report = setting.run().await;
        let class = FailureClass::ContextTooLarge;
        assert_eq!(failure(&report), (class, expected.to_owned()));
        assert!(setting.requests().is_empty());
        assert!(setting.port.facts().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_request_refused_for_its_size_is_sent_again_after_a_summary() {
    let setting = Setting::new(12, vec![refuse(), text_round(GOOD), text_round("done")]);
    let report = setting.run().await;
    completed(&report);
    assert_eq!(report.rounds, 2);
    let expected = [
        "round",
        "round end",
        "summary",
        "summary end",
        "round",
        "round end",
    ];
    assert_eq!(setting.order(), expected);
    assert!(setting.starts()[0].refused);
    let written = setting.ends().remove(0).expect("a summary");
    assert_eq!(written.method, SummaryMethod::ToAnchor, "not all again");
    let requests = setting.requests();
    assert!(requests[2].input_bytes() < requests[0].input_bytes());
}

#[tokio::test(start_paused = true)]
async fn a_second_refusal_in_a_row_ends_the_turn() {
    let setting = Setting::new(12, vec![refuse(), text_round(GOOD), refuse()]);
    let (class, _) = failure(&setting.run().await);
    assert_eq!(class, FailureClass::ContextTooLarge);
    assert_eq!(setting.requests().len(), 3);
    assert_eq!(setting.starts().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_old_refusal_does_not_block_a_conversation_that_cannot_get_shorter() {
    for answer in [text_round("done"), refuse()] {
        let setting = Setting::new(1, vec![answer]);
        setting.port.edit(|state| {
            state.older[0].rounds.push(refused_round(2, 1_000));
        });
        let report = setting.run().await;
        assert_eq!(setting.requests().len(), 1);
        assert!(setting.starts().is_empty());
        if let Outcome::Failed { failure, .. } = report.outcome {
            assert_eq!(failure.class, FailureClass::ContextTooLarge);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_failed_summary_after_a_refusal_ends_the_turn() {
    let setting = Setting::new(12, vec![refuse(), limited()]);
    let (class, _) = failure(&setting.run().await);
    assert_eq!(class, FailureClass::SummaryFailed);
    assert_eq!(setting.requests().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_refusal_right_after_a_switch_is_left_to_the_user() {
    let mut setting = Setting::new(12, vec![refuse()]);
    setting.spec.switched = true;
    let expected =
        "This conversation does not fit fake-model. Retry to choose who summarises it.".to_owned();
    assert_eq!(
        failure(&setting.run().await),
        (FailureClass::ContextTooLarge, expected)
    );
    assert_eq!(setting.requests().len(), 1);
    assert!(setting.starts().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_message_that_comes_during_a_summary_is_in_the_next_request() {
    let setting = Setting::new(26, vec![text_round(GOOD), text_round("done")]);
    setting.port.edit(|state| {
        state.steer_during_summary = Some(Steer {
            item: STEER,
            from_round: 1,
            text: "mind the tests",
        });
    });
    let report = setting.run().await;
    assert_eq!(report.delivered_steer, [STEER]);
    let next = &setting.requests()[1];
    assert_eq!(user(next, next.messages().len() - 1), "mind the tests");
}

#[tokio::test(start_paused = true)]
async fn a_stop_during_a_summary_ends_the_run_and_the_turn() {
    let setting = Setting::new(26, vec![vec![start(0), usage(7), Step::Hang]]);
    let stop = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        setting.cancel.cancel();
    };
    let (report, ()) = tokio::join!(setting.run(), stop);
    assert!(matches!(report.outcome, Outcome::Stopped { .. }));
    assert_eq!(setting.order(), ["summary", "summary end"]);
    let error = setting.ends().remove(0).expect_err("no summary");
    assert_eq!(error.failure, SummaryFailure::Stopped);
    assert_eq!(error.usage.input, 7, "what it cost is kept");
}

#[tokio::test(start_paused = true)]
async fn a_summary_does_not_use_the_time_of_the_turn() {
    let mut slow = vec![Step::Sleep(Duration::from_secs(30))];
    slow.extend(text_round(GOOD));
    let mut setting = Setting::new(26, vec![slow, text_round("done")]);
    setting.spec.config = config(|parts| parts.turn_active_budget = Duration::from_secs(5));
    let report = setting.run().await;
    completed(&report);
    assert!(report.active < Duration::from_secs(5));
}

fn other<'a>(provider: &'a FakeProvider) -> OtherWriter<'a> {
    OtherWriter {
        provider,
        model: ModelChoice {
            profile_id: ProfileId::from_bytes([77; 16]),
            provider_kind: BoundedText::new("fake").expect("fits"),
            model: BoundedText::new("large").expect("fits"),
        },
        system: Some("you are large".to_owned()),
        budget: ContextBudget::of_window(262_144, WindowSource::User, 229_376),
        first_event_max: FIRST_EVENT_MAX,
    }
}

#[tokio::test(start_paused = true)]
async fn the_chosen_old_model_writes_first_and_never_sees_the_new_message() {
    let setting = Setting::new(60, vec![text_round("done")]);
    let writer = FakeProvider::new(vec![text_round(GOOD)]);
    let opening = OpeningSummary {
        choice: CHOICE,
        writer: Some(other(&writer)),
        refused: false,
    };
    completed(&setting.run_with(Some(opening)).await);
    let start = setting.starts().remove(0);
    assert_eq!(start.choice, Some(CHOICE));
    assert_eq!(
        start.writer.map(|it| it.model),
        Some(other(&writer).model.model)
    );
    let sent = writer.requests();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].system(), Some("you are large"));
    assert!(!format!("{:?}", sent[0].messages()).contains("go on"));
    let waits = setting.port.state.lock().expect("lock").waits.clone();
    assert_eq!(waits, ["writer", "writer left", "model"]);
    let next = &setting.requests()[0];
    assert!(user(next, next.messages().len() - 1).ends_with("go on"));
    assert!(next.input_bytes() < 28_672 * 3 / 2, "it fits the new model");

    let failing = FakeProvider::new(vec![limited()]);
    let setting = Setting::new(60, Vec::new());
    let opening = OpeningSummary {
        choice: CHOICE,
        writer: Some(other(&failing)),
        refused: false,
    };
    let (class, _) = failure(&setting.run_with(Some(opening)).await);
    assert_eq!(class, FailureClass::SummaryFailed);
    assert!(setting.requests().is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_chosen_new_model_writes_in_parts_what_it_cannot_hold() {
    let setting = Setting::new(60, vec![text_round(GOOD)]);
    let opening = OpeningSummary {
        choice: CHOICE,
        writer: None,
        refused: false,
    };
    setting.run_with(Some(opening)).await;
    let start = setting.starts().remove(0);
    assert_eq!((start.choice, start.writer), (Some(CHOICE), None));
    let written = setting.ends().remove(0).expect("a summary");
    assert_eq!(written.method, SummaryMethod::Transcript);

    // After a refusal the whole conversation is not sent again, although it seems to fit.
    let setting = Setting::new(12, vec![text_round(GOOD), text_round("done")]);
    let opening = OpeningSummary {
        choice: CHOICE,
        writer: None,
        refused: true,
    };
    completed(&setting.run_with(Some(opening)).await);
    let written = setting.ends().remove(0).expect("a summary");
    assert_eq!(written.method, SummaryMethod::ToAnchor);
}
