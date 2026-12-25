//! Runs of the summary writer through the store: every end, reload, crash and rebuild.
use std::num::NonZeroU16;

use event_records::{BoundedText, Content, Usage, re_exports::PicoUsd};
use session::{
    AutoHold, FailedSummary, IdSource, RecoveryInput, SessionDb, SummaryClaim, SummaryFailure,
    SummaryMethod, SummaryRun, TurnSummary, WrittenSummary,
    re_exports::{ContextRootId, FailureClass, FailureMessage, ItemId, SummaryFocus, TurnId},
};
use work_queue::{InterruptReason, ItemPayload, SelectContextRoot, StateKind, TurnPayload};

use crate::{
    rebuild::{assert_rebuild_matches, summary_rows},
    roots::{KEEP, WHOLE, round, start},
    support::{Fixture, model},
};

impl Fixture {
    async fn start_summary(&mut self, focus: Option<&str>) -> ItemId {
        let focus = focus.map(|focus| SummaryFocus::new(focus).unwrap());
        let item = self
            .enqueue(ItemPayload::Turn(TurnPayload::Summarise { focus }))
            .await;
        let claim = SummaryClaim {
            item,
            writer: model(),
            choice: None,
            prompt_version: NonZeroU16::MIN,
            tokens_before: 90,
            at: self.now(),
        };
        let plan = self.session.claim_summary(claim, &mut self.ids).unwrap();
        self.commit(plan).await;
        item
    }

    pub async fn end_summary(
        &mut self,
        item: ItemId,
        result: Result<WrittenSummary, FailedSummary>,
    ) {
        let at = self.now();
        let plan = self
            .session
            .finish_summary(item, result, None, at, &mut self.ids)
            .unwrap();
        self.commit(plan).await;
    }

    async fn start_turn_summary(&mut self, tokens_before: u64) {
        let summary = TurnSummary {
            summary: self.ids.summary_id().unwrap(),
            refused: false,
            writer: model(),
            choice: None,
            prompt_version: NonZeroU16::MIN,
            tokens_before,
            at: self.now(),
        };
        let plan = self
            .session
            .start_turn_summary(summary, &mut self.ids)
            .unwrap();
        self.commit(plan).await;
    }

    async fn end_turn_summary(&mut self, result: Result<WrittenSummary, FailedSummary>) {
        let at = self.now();
        let plan = self
            .session
            .finish_turn_summary(result, at, &mut self.ids)
            .unwrap();
        self.commit(plan).await;
    }

    pub async fn recover(&mut self) {
        let input = RecoveryInput {
            reason: InterruptReason::Crash,
            recovery_reason: event_records::RecoveryReason::Crash,
            prior_fence: 1,
            attempts: Vec::new(),
            spools: Vec::new(),
            at: self.now(),
        };
        let plan = self.session.recover(&input, &mut self.ids).unwrap();
        self.commit(plan).await;
    }

    /// A command whose run ends without a root, by a failure or by a crash.
    pub async fn lost_summary(&mut self, crash: bool) {
        let item = self.start_summary(None).await;
        self.assert_reloads().await;
        if crash {
            self.recover().await;
        } else {
            self.end_summary(item, Err(failed(SummaryFailure::TooLong)))
                .await;
        }
    }

    async fn select_root(&mut self, turn: TurnId, root: Option<ContextRootId>) {
        let payload = TurnPayload::SelectContextRoot(SelectContextRoot { turn, root });
        let item = self.enqueue(ItemPayload::Turn(payload)).await;
        self.assert_reloads().await;
        let at = self.now();
        let plan = self
            .session
            .apply_select_context_root(item, at, &mut self.ids)
            .unwrap();
        self.commit(plan).await;
    }

    async fn state_of(&self, item: ItemId) -> StateKind {
        let raw = self.raw().await;
        let id = item.as_bytes().as_slice();
        let state = sqlx::query_scalar!("SELECT state FROM work_items WHERE item_id = ?1", id)
            .fetch_one(raw.pool())
            .await
            .expect("item");
        raw.close().await;
        state.parse().unwrap()
    }
}

pub fn failed(failure: SummaryFailure) -> FailedSummary {
    FailedSummary {
        message: Some(FailureMessage::truncated("no luck")),
        method: Some(SummaryMethod::Whole),
        requests: 1,
        latency_ms: 5,
        ..FailedSummary::unmeasured(failure)
    }
}

fn written(anchor: session::Anchor) -> WrittenSummary {
    WrittenSummary {
        anchor,
        text: Content::Inline(BoundedText::new("what happened").unwrap()),
        kept: Vec::new(),
        run: SummaryRun {
            method: SummaryMethod::Transcript,
            requests: 3,
            usage: Usage {
                input: 9,
                output: 4,
                cost: Some(PicoUsd::from_pico(77)),
                ..Usage::default()
            },
            served_model: Some(BoundedText::new("gpt-1").unwrap()),
            served_provider: Some(BoundedText::new("somewhere").unwrap()),
            latency_ms: 12,
        },
    }
}

#[tokio::test]
async fn a_command_is_stored_from_its_start_to_its_root() {
    let mut fixture = Fixture::new().await;
    let turn = fixture.turn_of(3).await;
    let item = fixture.start_summary(Some("the parser")).await;
    fixture.assert_reloads().await;
    assert_rebuild_matches(&fixture).await;
    let rows = summary_rows(&fixture).await;
    assert!(rows[0].contains(r#""command","the parser","#), "{rows:?}");
    assert!(rows[0].contains(r#""running",null"#), "{rows:?}");
    fixture.end_summary(item, Ok(written(round(turn, 2)))).await;
    fixture.assert_reloads().await;
    assert_rebuild_matches(&fixture).await;
    assert_eq!(fixture.state_of(item).await, StateKind::Succeeded);
    let rows = summary_rows(&fixture).await;
    assert_eq!(rows.len(), 1);
    let end = r#""completed",null,null,"transcript",3,9,4,0,0,0,77,null,"gpt-1","somewhere",12,"#;
    assert!(rows[0].contains(end), "{rows:?}");
}

#[tokio::test]
async fn every_failure_is_stored_with_its_reason_and_rebuilds() {
    let cases = [
        (
            SummaryFailure::Model(FailureClass::ProviderRateLimited),
            "provider_rate_limited",
        ),
        (SummaryFailure::UnusableAnswer, "unusable_answer"),
        (SummaryFailure::NotSmaller, "not_smaller"),
        (SummaryFailure::TooLong, "too_long"),
    ];
    let mut fixture = Fixture::new().await;
    fixture.turn_of(1).await;
    for (index, (failure, text)) in cases.into_iter().enumerate() {
        let item = fixture.start_summary(None).await;
        fixture.end_summary(item, Err(failed(failure))).await;
        fixture.assert_reloads().await;
        assert_eq!(fixture.state_of(item).await, StateKind::Failed);
        let rows = summary_rows(&fixture).await;
        let end = format!(r#""failed","{text}","no luck","whole",1,"#);
        assert!(rows[index].contains(&end), "{rows:?}");
    }
    assert!(fixture.db.load().await.unwrap().roots.is_empty());
    assert_rebuild_matches(&fixture).await;
}

#[tokio::test]
async fn a_crash_during_a_summary_leaves_an_interrupted_run() {
    let mut fixture = Fixture::new().await;
    fixture.turn_of(2).await;
    fixture.lost_summary(true).await;
    fixture.assert_reloads().await;
    assert_rebuild_matches(&fixture).await;
    let rows = summary_rows(&fixture).await;
    let end = r#""failed","interrupted",null,null,0,0,0,0,0,0,null,null,null,null,0,"#;
    assert!(rows[0].contains(end), "{rows:?}");
}

#[tokio::test]
async fn a_failed_run_in_a_turn_is_remembered_until_the_next_root() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    fixture.run_rounds(turn, 2).await;
    let attempt = async |fixture: &Fixture| {
        let view = fixture.db.read_context(turn, WHOLE, KEEP).await.unwrap();
        view.failed_summary
    };
    let failures = [
        (SummaryFailure::NotSmaller, 70, Some(70)),
        (SummaryFailure::Interrupted, 80, Some(70)),
        (SummaryFailure::Stopped, 90, Some(70)),
        (SummaryFailure::UnusableAnswer, 95, Some(95)),
    ];
    for (failure, tokens, expected) in failures {
        fixture.start_turn_summary(tokens).await;
        fixture.assert_reloads().await;
        fixture.end_turn_summary(Err(failed(failure))).await;
        assert_rebuild_matches(&fixture).await;
        let kept = attempt(&fixture).await;
        assert_eq!(kept.as_ref().map(|it| it.tokens), expected, "{failure:?}");
        assert_eq!(kept.map(|it| it.model), Some(model().model));
    }
    fixture.start_turn_summary(99).await;
    fixture.end_turn_summary(Ok(written(round(turn, 1)))).await;
    fixture.assert_reloads().await;
    assert_rebuild_matches(&fixture).await;
    assert_eq!(attempt(&fixture).await, None);
    assert!(fixture.in_effect(turn).is_some());
}

#[tokio::test]
async fn undo_and_redo_reload_and_rebuild() {
    let mut fixture = Fixture::new().await;
    let turn = fixture.turn_of(3).await;
    let root = fixture
        .summarise(session::RootPlace::AfterTurn(turn), round(turn, 2))
        .await;
    for (chosen, hold) in [(None, AutoHold::UntilFull), (Some(root), AutoHold::None)] {
        fixture.select_root(turn, chosen).await;
        fixture.assert_reloads().await;
        assert_rebuild_matches(&fixture).await;
        let row = fixture.db.read_turn(turn).await.unwrap().turn;
        assert_eq!(row.exit, start(chosen, hold));
    }
}
