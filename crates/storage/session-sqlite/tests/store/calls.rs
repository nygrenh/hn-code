//! Typed results of calls, and finding the calls of a branch.
use event_records::{
    BlobRef, BoundedText, MediaType, RESULT_MEDIA_TYPE, ResultContent, ResultField, ResultFields,
    ResultScalar, ResultValue, ToolResult,
};
use integrity_base::BlobDigest;
use session::{
    ApprovalDecision, CallFilter, CallHead, SessionDb, SessionEntity, ToolDecision, ValidationRule,
    re_exports::{Actor, AttemptId, ToolCallId, ToolStatus, TurnId},
};

use crate::support::{Fixture, assert_corrupt, command_payload, read_effects, tool_completed};

fn call(id: u8) -> ToolCallId {
    ToolCallId::from_bytes([id; 16])
}

fn inline() -> ToolResult {
    let field = ResultField {
        name: BoundedText::new("total").unwrap(),
        value: ResultValue::Scalar(ResultScalar::Int(7)),
    };
    ToolResult {
        truncated: true,
        reason: Some(BoundedText::new("match_limit").unwrap()),
        fields: ResultContent::Inline(ResultFields::new(vec![field]).unwrap()),
    }
}

fn in_blob() -> ToolResult {
    ToolResult {
        truncated: false,
        reason: None,
        fields: ResultContent::Blob(BlobRef {
            digest: BlobDigest::of(b"fields"),
            size: 6,
            media_type: MediaType::new(RESULT_MEDIA_TYPE).unwrap(),
        }),
    }
}

/// Requests, starts and ends child `id` of the open turn.
async fn run(fixture: &mut Fixture, turn: TurnId, id: u8, writes: bool, result: ToolResult) {
    if writes {
        let approval = fixture.pending_approval(turn, 1, id).await;
        let by = fixture.by();
        let approve = ApprovalDecision::Approve { remember: None };
        let plan = fixture
            .session
            .respond_approval(approval, &approve, by, None, &mut fixture.ids)
            .unwrap();
        fixture.commit(plan).await;
    } else {
        let auto = ToolDecision::AutoAllowed;
        fixture
            .request_tool(turn, 1, id, read_effects(), auto)
            .await;
    }
    fixture.start_tool(turn, call(id), id).await;
    let mut end = tool_completed(turn, call(id), ToolStatus::Ok);
    end.result = Some(result);
    fixture.event(end).await;
}

#[tokio::test]
async fn a_typed_result_is_stored_reloaded_and_registers_its_blob() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    fixture.open_round(turn).await;
    for (id, result) in [(1, inline()), (2, in_blob())] {
        run(&mut fixture, turn, id, false, result.clone()).await;
        let row = fixture.db.tool_call(call(id)).await.unwrap().unwrap();
        assert_eq!(row.result, Some(result));
    }
    let digest = BlobDigest::of(b"fields");
    assert!(fixture.db.blob_authorised(digest).await.unwrap());
    fixture.assert_reloads().await;

    let raw = fixture.raw().await;
    sqlx::query!("UPDATE tool_calls SET result = x'00' WHERE result IS NOT NULL")
        .execute(raw.pool())
        .await
        .unwrap();
    assert_corrupt(fixture.db.tool_call(call(1)).await, SessionEntity::ToolCall);
}

#[tokio::test]
async fn a_result_of_a_call_that_never_started_is_refused() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    fixture.open_round(turn).await;
    let auto = ToolDecision::AutoAllowed;
    fixture.request_tool(turn, 1, 1, read_effects(), auto).await;
    let mut end = tool_completed(turn, call(1), ToolStatus::Error);
    end.exit_code = None;
    end.result = Some(inline());
    let plan = fixture.build(|builder, ids| {
        builder.event(session::IdSource::event_id(ids)?, Actor::Master, end)?;
        Ok(())
    });
    assert_eq!(
        plan.unwrap_err().kind(),
        session::ErrorKind::Validation {
            rule: ValidationRule::InvalidToolCallState
        }
    );
}

#[tokio::test]
async fn calls_are_found_newest_first_by_every_filter() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let parent = fixture.ensure_parent(turn, round).await;
    for (id, writes) in [(1, true), (2, false), (3, true)] {
        run(&mut fixture, turn, id, writes, inline()).await;
    }
    let find = async |filter: CallFilter, limit| -> Vec<CallHead> {
        fixture.db.branch_calls(turn, filter, limit).await.unwrap()
    };
    let ids =
        |heads: &[CallHead]| -> Vec<_> { heads.iter().map(|head| head.tool_call_id).collect() };
    let all = find(CallFilter::default(), 10).await;
    assert_eq!(ids(&all), [call(3), call(2), call(1)]);
    let changes: Vec<_> = all.iter().map(|head| head.changes_since).collect();
    assert_eq!(changes, [0, 1, 1], "only the later writes count");
    assert!(
        all.iter()
            .all(|head| head.parent == Some(parent) && head.ended_at.is_some())
    );
    assert_eq!(ids(&find(CallFilter::default(), 1).await), [call(3)]);

    let none: [ToolCallId; 0] = [];
    for (filter, want) in [
        (
            CallFilter {
                ids: Some((call(1), call(2))),
                ..CallFilter::default()
            },
            vec![call(2), call(1)],
        ),
        (
            CallFilter {
                tool: Some("run_script".to_owned()),
                ..CallFilter::default()
            },
            vec![parent],
        ),
        (
            CallFilter {
                contains: Some("dit".to_owned()),
                parent: Some(parent),
                turn: Some(turn),
                ..CallFilter::default()
            },
            vec![call(3), call(2), call(1)],
        ),
        (
            CallFilter {
                contains: Some("absent".to_owned()),
                ..CallFilter::default()
            },
            none.to_vec(),
        ),
        (
            CallFilter {
                except: Some(parent),
                ..CallFilter::default()
            },
            none.to_vec(),
        ),
    ] {
        assert_eq!(ids(&find(filter.clone(), 10).await), want, "{filter:?}");
    }
    let item = fixture.enqueue(command_payload()).await;
    let at = fixture.now();
    let plan = fixture
        .session
        .claim_workspace_action(
            item,
            AttemptId::from_bytes([7; 16]),
            BoundedText::new("make").unwrap(),
            at,
            &mut fixture.ids,
        )
        .unwrap();
    fixture.commit(plan).await;
    let newest = fixture.db.branch_calls(turn, CallFilter::default(), 1);
    let running = newest.await.unwrap()[0].changes_since;
    assert_eq!(running, 1, "a user's command may be changing files");

    let elsewhere = TurnId::from_bytes([99; 16]);
    let found = fixture
        .db
        .branch_calls(elsewhere, CallFilter::default(), 10);
    assert!(found.await.unwrap().is_empty());
}
