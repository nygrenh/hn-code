//! `allow_rules`.
use crate::prelude::*;

use event_records::EventSeq;
use id_base::RuleId;
use session::{AllowRule, AllowRuleRecord};
use work_queue::{AllowMatcher, AllowRuleTool, RulePattern};

use crate::{
    columns::{
        ActorColumns, actor_from, blob, bytes_from, optional_blob, optional_bytes_from,
        optional_seq_from, seq, seq_from, text_from,
    },
    error::corrupt,
};

use super::one_row;

const ENTITY: SessionEntity = SessionEntity::AllowRule;

struct RuleRow {
    rule_id: Vec<u8>,
    tool_name: String,
    effect: String,
    matcher: String,
    pattern: String,
    environment: Option<Vec<u8>>,
    added_seq: i64,
    removed_seq: Option<i64>,
    added_by_kind: String,
    added_by_device: Option<Vec<u8>>,
}

impl TryFrom<RuleRow> for AllowRuleRecord {
    type Error = session::Error;

    fn try_from(row: RuleRow) -> StoreResult<Self> {
        let pattern = || RulePattern::new(row.pattern.clone()).stored(ENTITY, "pattern");
        let matcher = match row.matcher.as_str() {
            "any" if row.pattern.is_empty() => AllowMatcher::Any,
            "argv_prefix" => AllowMatcher::ArgvPrefix(pattern()?),
            "path_glob" => AllowMatcher::PathGlob(pattern()?),
            _ => return Err(corrupt(ENTITY, "matcher")),
        };
        Ok(Self {
            rule: AllowRule {
                id: bytes_from(&row.rule_id, ENTITY, "rule_id")?,
                tool: AllowRuleTool::new(row.tool_name.clone()).stored(ENTITY, "tool_name")?,
                effect: text_from(&row.effect, ENTITY, "effect")?,
                matcher,
                environment: optional_bytes_from(
                    row.environment.as_deref(),
                    ENTITY,
                    "environment",
                )?,
            },
            added_seq: seq_from(row.added_seq, ENTITY, "added_seq")?,
            removed_seq: optional_seq_from(row.removed_seq, ENTITY, "removed_seq")?,
            added_by: actor_from(
                &row.added_by_kind,
                row.added_by_device.as_deref(),
                ENTITY,
                "added_by",
            )?,
        })
    }
}

/// Returns a matcher's `matcher` and `pattern` columns.
pub(crate) fn matcher_columns(matcher: &AllowMatcher) -> (&'static str, &str) {
    match matcher {
        AllowMatcher::Any => ("any", ""),
        AllowMatcher::ArgvPrefix(pattern) => ("argv_prefix", pattern.as_str()),
        AllowMatcher::PathGlob(pattern) => ("path_glob", pattern.as_str()),
    }
}

pub(super) async fn insert(
    conn: &mut SqliteConnection,
    record: &AllowRuleRecord,
) -> StoreResult<()> {
    let id = blob(&record.rule.id);
    let tool = record.rule.tool.as_str();
    let effect = record.rule.effect.as_str();
    let (matcher, pattern) = matcher_columns(&record.rule.matcher);
    let environment = optional_blob(record.rule.environment.as_ref());
    let added = seq(record.added_seq)?;
    let removed = record.removed_seq.map(seq).transpose()?;
    let actor = ActorColumns::from(record.added_by);
    sqlx::query!(
        "INSERT INTO allow_rules
           (rule_id, tool_name, effect, matcher, pattern, added_seq, removed_seq,
            added_by_kind, added_by_device, environment)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        id,
        tool,
        effect,
        matcher,
        pattern,
        added,
        removed,
        actor.kind,
        actor.device,
        environment,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

pub(super) async fn remove(
    conn: &mut SqliteConnection,
    rule: RuleId,
    removed: EventSeq,
) -> StoreResult<()> {
    let id = blob(&rule);
    let removed = seq(removed)?;
    let changed = sqlx::query!(
        "UPDATE allow_rules SET removed_seq = ?1 WHERE rule_id = ?2 AND removed_seq IS NULL",
        removed,
        id,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "unknown rule")
}

/// Reads every rule, removed ones too.
pub(crate) async fn read_rules(conn: &mut SqliteConnection) -> StoreResult<Vec<AllowRuleRecord>> {
    let rows = sqlx::query_as!(
        RuleRow,
        "SELECT rule_id, tool_name, effect, matcher, pattern, environment, added_seq, removed_seq,
                added_by_kind, added_by_device
         FROM allow_rules ORDER BY rule_id"
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter().map(AllowRuleRecord::try_from).collect()
}
