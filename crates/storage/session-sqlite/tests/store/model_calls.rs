//! Model-call cost, served route and replay state through the projection and branch view.
use event_records::{
    BlobRef, BoundedText, FinishReason, MediaType, ModelCallStatus, REPLAY_MEDIA_TYPE, ReplayBody,
    ReplayContent, Usage,
};
use session::{
    BranchLimits, CompletionPath, ErrorKind, ModelCallCompleted, SessionDb, SessionEntity,
    re_exports::{BlobDigest, PicoUsd, TurnId},
};

use crate::support::{Fixture, assert_corrupt};

const FORMAT: &str = "openrouter.reasoning_details.v1";

fn completed(
    turn: TurnId,
    round: u32,
    cost: Option<u64>,
    replay: Option<ReplayBody>,
) -> ModelCallCompleted {
    ModelCallCompleted {
        turn_id: turn,
        round,
        status: ModelCallStatus::Ok,
        finish_reason: Some(FinishReason::ToolUse),
        intent_count: 1,
        error_class: None,
        usage: Usage {
            input: 10,
            output: 2,
            cost: cost.map(PicoUsd::from_pico),
            upstream_cost: cost.map(|cost| PicoUsd::from_pico(cost.saturating_mul(2))),
            ..Usage::default()
        },
        latency_ms: 3,
        first_event_ms: Some(1),
        served_model: Some(BoundedText::new("openai/gpt-5").unwrap()),
        served_provider: replay.as_ref().map(|_| BoundedText::new("OpenAI").unwrap()),
        replay: replay.map(|body| ReplayContent {
            format: BoundedText::new(FORMAT).unwrap(),
            body,
        }),
    }
}

fn replay_blob() -> BlobRef {
    BlobRef {
        digest: BlobDigest::from_bytes([9; 32]),
        size: 100_000,
        media_type: MediaType::new(REPLAY_MEDIA_TYPE).unwrap(),
    }
}

fn limits() -> BranchLimits {
    BranchLimits {
        max_turns: 8,
        max_bytes: 1 << 20,
        include_thinking: false,
        current: None,
    }
}

/// A completed turn whose rounds carry inline, blob and no replay state.
async fn costed_turn(fixture: &mut Fixture) -> (TurnId, Vec<ModelCallCompleted>) {
    let (item, turn) = fixture.start_turn().await;
    let calls = vec![
        completed(
            turn,
            1,
            Some(1_500),
            Some(ReplayBody::Inline(
                BoundedText::new("[{\"type\":\"x\"}]").unwrap(),
            )),
        ),
        completed(turn, 2, None, Some(ReplayBody::Blob(replay_blob()))),
        completed(turn, 3, Some(500), None),
    ];
    for call in &calls {
        fixture.open_round(turn).await;
        fixture.event(call.clone()).await;
        fixture
            .event(session::RoundAdmissionClosed {
                turn_id: turn,
                round: call.round,
                admission: event_records::RoundAdmission {
                    admitted: 0,
                    cutoff: Some(event_records::RoundCutoff::Steer),
                },
            })
            .await;
    }
    fixture.complete(item, CompletionPath::Completed).await;
    (turn, calls)
}

#[tokio::test]
async fn cost_served_route_and_replay_round_trip_through_the_branch_view() {
    let mut fixture = Fixture::new().await;
    let (turn, calls) = costed_turn(&mut fixture).await;
    fixture.assert_reloads().await;

    let view = fixture.db.branch_view(turn, limits()).await.unwrap();
    let stored = &view.turns[0];
    let replays: Vec<_> = stored
        .rounds
        .iter()
        .map(|round| round.replay.clone())
        .collect();
    let expected: Vec<_> = calls.iter().map(|call| call.replay.clone()).collect();
    assert_eq!(replays, expected);
    assert_eq!(
        stored
            .rounds
            .iter()
            .map(|round| round.round)
            .collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert_eq!(stored.turn.usage.cost, Some(PicoUsd::from_pico(2_000)));
    assert_eq!(
        stored.turn.usage.upstream_cost,
        Some(PicoUsd::from_pico(4_000))
    );
    assert_eq!(stored.turn.usage.input, 30);
    assert!(
        fixture
            .db
            .blob_authorised(replay_blob().digest)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn an_open_round_has_no_round_record_and_its_row_reloads() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    fixture.open_round(turn).await;
    fixture
        .event(completed(
            turn,
            1,
            None,
            Some(ReplayBody::Blob(replay_blob())),
        ))
        .await;
    fixture
        .event(session::RoundAdmissionClosed {
            turn_id: turn,
            round: 1,
            admission: event_records::RoundAdmission {
                admitted: 0,
                cutoff: Some(event_records::RoundCutoff::Steer),
            },
        })
        .await;
    fixture.open_round(turn).await;
    let view = fixture.db.branch_view(turn, limits()).await.unwrap();
    assert_eq!(view.turns[0].rounds.len(), 1);

    let snapshot = fixture.db.load().await.unwrap();
    let calls = &snapshot.running.unwrap().model_calls;
    assert_eq!(calls.len(), 2);
    let first = &calls[0];
    assert_eq!(first.usage.unwrap().cost, None);
    assert_eq!(
        first.served_model.as_ref().unwrap().as_str(),
        "openai/gpt-5"
    );
    assert_eq!(first.served_provider.as_ref().unwrap().as_str(), "OpenAI");
    assert_eq!(
        first.replay.as_ref().unwrap().body,
        ReplayBody::Blob(replay_blob())
    );
    let open = &calls[1];
    assert_eq!(
        (&open.served_model, &open.replay, open.usage),
        (&None, &None, None)
    );
}

#[tokio::test]
async fn a_cost_beyond_the_column_range_is_rejected_without_a_partial_commit() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    fixture.open_round(turn).await;
    let call = completed(turn, 1, Some(u64::MAX / 2 + 1), None);
    let plan = fixture
        .build(|builder, ids| {
            builder.event(
                session::IdSource::event_id(ids)?,
                session::re_exports::Actor::Master,
                call,
            )?;
            Ok(())
        })
        .unwrap();
    let error = fixture.commit_err(plan).await;
    assert!(
        matches!(
            error.kind(),
            ErrorKind::InvalidValue {
                field: "usage_cost"
            }
        ),
        "{error:?}"
    );
    fixture.assert_reloads().await;
}

#[tokio::test]
async fn tampered_replay_columns_read_as_corrupt() {
    let mut fixture = Fixture::new().await;
    let (turn, _) = costed_turn(&mut fixture).await;
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE model_calls SET replay_format = 'has space' WHERE round = 1")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert_corrupt(
        fixture.db.branch_view(turn, limits()).await,
        SessionEntity::Turn,
    );

    sqlx::query!("UPDATE model_calls SET replay_format = 'ok' WHERE round = 1")
        .execute(raw.pool())
        .await
        .expect("restore");
    sqlx::query!(
        "UPDATE model_calls SET replay_media_type = 'text/plain' WHERE replay_blob IS NOT NULL"
    )
    .execute(raw.pool())
    .await
    .expect("tamper");
    assert_corrupt(
        fixture.db.branch_view(turn, limits()).await,
        SessionEntity::Turn,
    );
}

#[tokio::test]
async fn permission_cutoff_survives_reload_and_rebuild() {
    use event_records::{RoundAdmission, RoundCutoff, ToolStatus};
    use session::ApprovalDecision;

    let mut fixture = Fixture::new().await;
    let (item, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let mut call = completed(turn, round, None, None);
    call.intent_count = 3;
    fixture.event(call).await;
    let id = fixture.fresh();
    let approval = fixture.pending_approval(turn, round, id).await;
    let by = fixture.by();
    let plan = fixture
        .session
        .respond_approval(
            approval,
            &ApprovalDecision::Deny { reason: None },
            by,
            None,
            &mut fixture.ids,
        )
        .unwrap();
    fixture.commit(plan).await;
    fixture.assert_reloads().await;
    let mut end = crate::support::tool_completed(
        turn,
        id_base::ToolCallId::from_bytes([id; 16]),
        ToolStatus::Denied,
    );
    end.exit_code = None;
    fixture.event(end).await;
    fixture.complete(item, CompletionPath::Completed).await;
    fixture.assert_reloads().await;
    let view = fixture.db.branch_view(turn, limits()).await.unwrap();
    assert_eq!(
        view.turns[0].rounds[0].admission,
        Some(RoundAdmission {
            admitted: 1,
            cutoff: Some(RoundCutoff::PermissionDenied),
        })
    );
    crate::rebuild::assert_rebuild_matches(&fixture).await;
}
