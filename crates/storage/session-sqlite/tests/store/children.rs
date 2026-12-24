//! Child pages: every storable row is readable, and a live parent lists its open children.
use event_records::{ArgsContent, BoundedText, BoundedVec, CaptureState, ToolCapture, ToolSubject};
use session::re_exports::ToolStatus;
use session::{ErrorKind, SessionDb, ToolDecision, re_exports::ToolCallId};

use crate::support::{Fixture, read_effects, tool_completed};

const PAGE: u32 = 60 * 1024;

fn call(id: u8) -> ToolCallId {
    ToolCallId::from_bytes([id; 16])
}

/// Text whose every byte takes six in JSON.
fn control<const MAX: usize>(len: usize) -> BoundedText<MAX> {
    BoundedText::new("\u{1b}".repeat(len)).unwrap()
}

#[tokio::test]
async fn the_widest_child_row_is_readable_and_costs_only_summary_text() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let parent = fixture.ensure_parent(turn, round).await;
    fixture
        .request_tool_with(
            turn,
            round,
            1,
            read_effects(),
            ToolDecision::AutoAllowed,
            |request| {
                let args = control::<16_384>(16_384);
                request.args_digest = integrity_base::BlobDigest::of(args.as_str().as_bytes());
                request.args_size = args.as_str().len() as u64;
                request.args = ArgsContent::Inline(args);
                request.subject = ToolSubject::Paths {
                    paths: BoundedVec::new(vec![control(512); 4]).unwrap(),
                    omitted: u32::MAX,
                };
            },
        )
        .await;
    fixture.start_tool(turn, call(1), 1).await;
    let mut completed = tool_completed(turn, call(1), ToolStatus::Ok);
    completed.summary = control(4096);
    completed.output_preview = control(4096);
    completed.capture = Some(ToolCapture {
        state: CaptureState::Complete,
        retained_start: 0,
        retained_bytes: 4096,
        total_bytes: Some(4096),
        loss: None,
        inline: Some(control(4096)),
    });
    fixture.event(completed).await;

    let page = fixture.db.read_children(parent, None, PAGE).await.unwrap();
    assert_eq!((page.rows.len(), page.next), (1, None));
    let mut stored = fixture.db.tool_call(call(1)).await.unwrap().unwrap();
    let mut read = page.rows[0].clone();
    let summary = read.summary.take().unwrap();
    let whole = stored.summary.take().unwrap();
    assert!(whole.as_str().starts_with(summary.as_str()) && !summary.as_str().is_empty());
    assert_eq!(read, stored);
}

#[tokio::test]
async fn a_live_parent_lists_its_open_children_with_an_exact_count() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let parent = fixture.ensure_parent(turn, round).await;
    for id in 1..=4 {
        let auto = ToolDecision::AutoAllowed;
        fixture
            .request_tool(turn, round, id, read_effects(), auto)
            .await;
        fixture.start_tool(turn, call(id), id).await;
    }
    fixture.finish_tool(turn, call(2), ToolStatus::Ok).await;
    let open = fixture.db.read_open_children(parent, PAGE).await.unwrap();
    let ids: Vec<_> = open.rows.iter().map(|row| row.tool_call_id).collect();
    assert_eq!((open.total, ids), (3, vec![call(1), call(3), call(4)]));
    let head = fixture.db.load().await.unwrap().summary.head;
    assert_eq!(open.head, head);

    let bounded = fixture.db.read_open_children(parent, 6000).await.unwrap();
    assert_eq!((bounded.total, bounded.rows.len()), (3, 1));
    let kind = |error: session::Error| error.kind();
    assert_eq!(
        kind(fixture.db.read_open_children(parent, 1).await.unwrap_err()),
        ErrorKind::InvalidValue {
            field: "byte_limit"
        }
    );
    for unknown in [call(1), call(99)] {
        let error = fixture.db.read_open_children(unknown, PAGE).await;
        assert!(matches!(
            kind(error.unwrap_err()),
            ErrorKind::NotFound { .. }
        ));
    }

    for id in [1, 3, 4] {
        fixture.finish_tool(turn, call(id), ToolStatus::Ok).await;
    }
    fixture.finish_parent(turn).await;
    let closed = fixture.db.read_open_children(parent, PAGE).await.unwrap();
    assert_eq!((closed.total, closed.rows.len()), (0, 0));
}

#[tokio::test]
async fn a_turn_reads_how_its_parent_ended_with_its_omitted_calls() {
    let mut fixture = Fixture::new().await;
    let (item, first) = fixture.start_turn().await;
    assert_eq!(fixture.db.parent_turn(first).await.unwrap(), None);
    fixture
        .event(session::ModelCallStarted {
            turn_id: first,
            round: 1,
            profile_id: crate::support::profile(),
            model: BoundedText::new("gpt").unwrap(),
            context_root_id: None,
            context_bytes: 10,
            context_turns: 1,
        })
        .await;
    fixture
        .event(session::ModelCallCompleted {
            turn_id: first,
            round: 1,
            status: event_records::ModelCallStatus::Ok,
            finish_reason: Some(event_records::FinishReason::ToolUse),
            intent_count: 3,
            error_class: None,
            usage: event_records::Usage::default(),
            latency_ms: 5,
            first_event_ms: None,
            served_model: None,
            served_provider: None,
            replay: None,
        })
        .await;
    let class = work_queue::FailureClass::TurnBudgetExceeded;
    let path = session::CompletionPath::Failed {
        class,
        message: None,
        detail: None,
    };
    fixture.complete(item, path).await;
    let (_, second) = fixture.start_turn().await;
    assert_eq!(
        fixture.db.parent_turn(second).await.unwrap(),
        Some(session::ParentTurn {
            turn: first,
            state: session::TurnState::Failed,
            failure_class: Some(class),
            effects: Some(work_queue::Effects::None),
            omitted_calls: 3,
        })
    );
    let unknown = session::re_exports::TurnId::from_bytes([99; 16]);
    assert!(matches!(
        fixture.db.parent_turn(unknown).await.unwrap_err().kind(),
        ErrorKind::NotFound { .. }
    ));
}
