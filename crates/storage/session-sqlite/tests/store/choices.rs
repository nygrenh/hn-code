//! The question which model writes a summary, through the store: every end, reload and rebuild.
use std::num::NonZeroU16;

use event_records::BoundedText;
use session::{
    ChoiceEnd, ChoiceEvidence, ChoiceNeed, ChoiceQuestion, ChoiceSize, IdSource, ModelChoice,
    SessionDb, SessionEntity, SessionStatus, SummaryClaim, SummaryFailure, SummaryWriter,
    WithdrawnReason,
    re_exports::{ItemId, ProfileId, SummaryChoiceId},
};
use work_queue::{ItemPayload, TurnPayload};

use crate::{
    rebuild::assert_rebuild_matches,
    summaries::failed,
    support::{Fixture, assert_corrupt, model},
};

fn small_model() -> ModelChoice {
    ModelChoice {
        profile_id: ProfileId::from_bytes([5; 16]),
        provider_kind: BoundedText::new("local").unwrap(),
        model: BoundedText::new("qwen").unwrap(),
    }
}

impl Fixture {
    async fn ask(&mut self, item: ItemId, evidence: ChoiceEvidence) -> SummaryChoiceId {
        let tree = self.session.state().tree();
        let leaf = tree.active_leaf().unwrap();
        let need = ChoiceNeed {
            item,
            question: ChoiceQuestion {
                leaf,
                base_root: tree.turn(leaf).unwrap().exit.root,
                old: model(),
                new: small_model(),
            },
            size: ChoiceSize {
                conversation_tokens: 210_000,
                limit_tokens: 28_000,
                evidence,
            },
        };
        let at = self.now();
        let plan = self.session.ask_choice(need, at, &mut self.ids).unwrap();
        self.commit(plan).await;
        self.assert_reloads().await;
        assert_rebuild_matches(self).await;
        self.session.summary().unwrap().pending_choice.unwrap()
    }

    async fn asked(evidence: ChoiceEvidence) -> (Self, ItemId, SummaryChoiceId) {
        let mut fixture = Self::new().await;
        fixture.turn_of(2).await;
        let command = ItemPayload::Turn(TurnPayload::Summarise { focus: None });
        let item = fixture.enqueue(command).await;
        let choice = fixture.ask(item, evidence).await;
        (fixture, item, choice)
    }

    async fn choose(&mut self, choice: SummaryChoiceId, writer: SummaryWriter) {
        let by = self.by();
        let plan = self
            .session
            .answer_choice(choice, writer, by, None, &mut self.ids)
            .unwrap();
        self.commit(plan).await;
        self.assert_reloads().await;
        assert_rebuild_matches(self).await;
    }

    async fn claim_by(&mut self, item: ItemId, writer: ModelChoice, choice: SummaryChoiceId) {
        let claim = SummaryClaim {
            item,
            writer,
            choice: Some(choice),
            prompt_version: NonZeroU16::MIN,
            tokens_before: 90,
            at: self.now(),
        };
        let plan = self.session.claim_summary(claim, &mut self.ids).unwrap();
        self.commit(plan).await;
        self.assert_reloads().await;
        assert_rebuild_matches(self).await;
    }

    /// The only question as a master that opens the session anew sees it.
    async fn stored_choice(&self) -> (Option<ChoiceEnd>, bool) {
        let snapshot = self.db.load().await.expect("load");
        let [choice] = snapshot.choices.as_slice() else {
            panic!("one question");
        };
        (choice.resolution.map(|it| it.end), choice.spent)
    }
}

#[tokio::test]
async fn every_answer_survives_a_reload_and_a_rebuild() {
    for (writer, chosen) in [
        (SummaryWriter::Old, model()),
        (SummaryWriter::New, small_model()),
    ] {
        let (mut fixture, item, choice) = Fixture::asked(ChoiceEvidence::Refused).await;
        let summary = fixture.db.load().await.expect("load").summary;
        assert_eq!(summary.status, SessionStatus::AwaitingChoice);
        fixture.choose(choice, writer).await;
        let answered = Some(ChoiceEnd::Answered(writer));
        assert_eq!(fixture.stored_choice().await, (answered, false));

        // A crash leaves the answer standing; a failure of the run uses it up.
        fixture.claim_by(item, chosen.clone(), choice).await;
        fixture.recover().await;
        fixture.assert_reloads().await;
        assert_eq!(fixture.stored_choice().await, (answered, false));
        let command = ItemPayload::Turn(TurnPayload::Summarise { focus: None });
        let item = fixture.enqueue(command).await;
        fixture.claim_by(item, chosen, choice).await;
        let end = failed(SummaryFailure::TooLong);
        fixture.end_summary(item, Err(end)).await;
        fixture.assert_reloads().await;
        assert_rebuild_matches(&fixture).await;
        assert_eq!(fixture.stored_choice().await, (answered, true));
    }
}

#[tokio::test]
async fn every_withdrawal_survives_a_reload_and_a_rebuild() {
    for reason in [
        WithdrawnReason::MessageGone,
        WithdrawnReason::ModelChanged,
        WithdrawnReason::ConversationChanged,
        WithdrawnReason::FitsNow,
    ] {
        let (mut fixture, _, choice) = Fixture::asked(ChoiceEvidence::Estimated).await;
        let by = fixture.by().by;
        let event = session::SummaryChoiceResolved {
            choice_id: choice,
            end: ChoiceEnd::Withdrawn(reason),
        };
        let plan = fixture.build(|builder, ids| {
            builder.event(ids.event_id()?, by, event)?;
            Ok(())
        });
        fixture.commit(plan.unwrap()).await;
        fixture.assert_reloads().await;
        assert_rebuild_matches(&fixture).await;
        let end = Some(ChoiceEnd::Withdrawn(reason));
        assert_eq!(fixture.stored_choice().await, (end, false));
    }
}

#[tokio::test]
async fn a_question_whose_item_does_not_wait_is_corrupt() {
    let (fixture, _, _) = Fixture::asked(ChoiceEvidence::Estimated).await;
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE summary_choices SET item_id = (SELECT item_id FROM turns)")
        .execute(raw.pool())
        .await
        .expect("tamper");
    raw.close().await;
    let snapshot = fixture.db.load().await.expect("load");
    assert_corrupt(
        session::Session::restore(snapshot, work_queue::QueueLimits::default()),
        SessionEntity::SummaryChoice,
    );
}
