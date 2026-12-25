//! `summary_choices`.
use crate::prelude::*;

use event_records::BoundedText;
use id_base::SummaryChoiceId;
use session::{
    ChoiceEnd, ChoiceQuestion, ChoiceResolution, ChoiceSize, ModelChoice, SummaryChoiceRecord,
    SummaryWriter,
};

use crate::{
    columns::{
        ActorColumns, actor_from, blob, bytes_from, int, int_from, optional_blob,
        optional_bytes_from, optional_text_from, seq, seq_from, text_from,
    },
    error::corrupt,
};

use super::one_row;

const ENTITY: SessionEntity = SessionEntity::SummaryChoice;

pub(super) async fn insert(
    conn: &mut SqliteConnection,
    record: &SummaryChoiceRecord,
) -> StoreResult<()> {
    let question = &record.question;
    let id = blob(&record.choice_id);
    let item = blob(&record.item_id);
    let leaf = blob(&question.leaf);
    let root = optional_blob(question.base_root.as_ref());
    let old_profile = blob(&question.old.profile_id);
    let old_provider = question.old.provider_kind.as_str();
    let old_model = question.old.model.as_str();
    let new_profile = blob(&question.new.profile_id);
    let new_provider = question.new.provider_kind.as_str();
    let new_model = question.new.model.as_str();
    let tokens = int(record.size.conversation_tokens, "conversation_tokens")?;
    let limit = int(record.size.limit_tokens, "limit_tokens")?;
    let evidence = record.size.evidence.as_str();
    let asked = seq(record.asked_seq)?;
    sqlx::query!(
        "INSERT INTO summary_choices
           (choice_id, item_id, leaf_turn_id, base_root_id, old_profile_id, old_provider_kind,
            old_model, new_profile_id, new_provider_kind, new_model, conversation_tokens,
            limit_tokens, evidence, state, asked_seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 'pending', ?14)",
        id,
        item,
        leaf,
        root,
        old_profile,
        old_provider,
        old_model,
        new_profile,
        new_provider,
        new_model,
        tokens,
        limit,
        evidence,
        asked,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

pub(super) async fn end(
    conn: &mut SqliteConnection,
    choice: SummaryChoiceId,
    resolution: ChoiceResolution,
) -> StoreResult<()> {
    let id = blob(&choice);
    let (state, reason) = match resolution.end {
        ChoiceEnd::Answered(SummaryWriter::Old) => ("old", None),
        ChoiceEnd::Answered(SummaryWriter::New) => ("new", None),
        ChoiceEnd::Withdrawn(reason) => ("withdrawn", Some(reason.as_str())),
    };
    let by = ActorColumns::from(resolution.by);
    let resolved = seq(resolution.seq)?;
    let changed = sqlx::query!(
        "UPDATE summary_choices SET state = ?2, withdrawn_reason = ?3, resolved_by_kind = ?4,
           resolved_by_device = ?5, resolved_seq = ?6
         WHERE choice_id = ?1 AND state = 'pending'",
        id,
        state,
        reason,
        by.kind,
        by.device,
        resolved,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "pending")
}

/// Reads every question. An answer is spent once a run with it came to its own end, as
/// [`SummaryEnd::is_final`](session::SummaryEnd::is_final) says.
pub(crate) async fn read_choices(
    conn: &mut SqliteConnection,
) -> StoreResult<Vec<SummaryChoiceRecord>> {
    let rows = sqlx::query!(
        r#"SELECT choice_id, item_id, leaf_turn_id, base_root_id, old_profile_id,
                  old_provider_kind, old_model, new_profile_id, new_provider_kind, new_model,
                  conversation_tokens, limit_tokens, evidence, state, withdrawn_reason,
                  resolved_by_kind, resolved_by_device, asked_seq, resolved_seq,
                  EXISTS (SELECT 1 FROM context_summaries AS run
                          WHERE run.choice_id = summary_choices.choice_id
                            AND (run.state = 'completed'
                                 OR (run.state = 'failed'
                                     AND run.failure NOT IN ('stopped','interrupted'))))
                    AS "spent!: bool"
           FROM summary_choices ORDER BY asked_seq"#
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter()
        .map(|row| {
            let end = match (row.state.as_str(), row.withdrawn_reason.as_deref()) {
                ("pending", None) => None,
                ("old", None) => Some(ChoiceEnd::Answered(SummaryWriter::Old)),
                ("new", None) => Some(ChoiceEnd::Answered(SummaryWriter::New)),
                ("withdrawn", reason) => Some(ChoiceEnd::Withdrawn(
                    optional_text_from(reason, ENTITY, "withdrawn_reason")?
                        .ok_or_else(|| corrupt(ENTITY, "withdrawn_reason"))?,
                )),
                _ => return Err(corrupt(ENTITY, "state")),
            };
            let resolution = match (end, row.resolved_by_kind, row.resolved_seq) {
                (None, None, None) => None,
                (Some(end), Some(kind), Some(resolved)) => Some(ChoiceResolution {
                    end,
                    by: actor_from(
                        &kind,
                        row.resolved_by_device.as_deref(),
                        ENTITY,
                        "resolved_by",
                    )?,
                    seq: seq_from(resolved, ENTITY, "resolved_seq")?,
                }),
                _ => return Err(corrupt(ENTITY, "resolved")),
            };
            Ok(SummaryChoiceRecord {
                choice_id: bytes_from(&row.choice_id, ENTITY, "choice_id")?,
                item_id: bytes_from(&row.item_id, ENTITY, "item_id")?,
                question: ChoiceQuestion {
                    leaf: bytes_from(&row.leaf_turn_id, ENTITY, "leaf_turn_id")?,
                    base_root: optional_bytes_from(
                        row.base_root_id.as_deref(),
                        ENTITY,
                        "base_root_id",
                    )?,
                    old: model_from(&row.old_profile_id, &row.old_provider_kind, &row.old_model)?,
                    new: model_from(&row.new_profile_id, &row.new_provider_kind, &row.new_model)?,
                },
                size: ChoiceSize {
                    conversation_tokens: int_from(
                        row.conversation_tokens,
                        ENTITY,
                        "conversation_tokens",
                    )?,
                    limit_tokens: int_from(row.limit_tokens, ENTITY, "limit_tokens")?,
                    evidence: text_from(&row.evidence, ENTITY, "evidence")?,
                },
                asked_seq: seq_from(row.asked_seq, ENTITY, "asked_seq")?,
                resolution,
                spent: row.spent,
            })
        })
        .collect()
}

fn model_from(profile: &[u8], provider: &str, model: &str) -> StoreResult<ModelChoice> {
    Ok(ModelChoice {
        profile_id: bytes_from(profile, ENTITY, "profile_id")?,
        provider_kind: BoundedText::new(provider).stored(ENTITY, "provider_kind")?,
        model: BoundedText::new(model).stored(ENTITY, "model")?,
    })
}
