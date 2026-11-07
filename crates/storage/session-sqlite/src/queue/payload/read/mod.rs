//! Reads a payload back from the side table its kind names.
use crate::prelude::*;

use id_base::ItemId;
use work_queue::{
    AllowMatcher, AllowRuleSpec, AllowRuleTool, ApplyStrategy, ApplyTarget, ApprovalTimeout, Argv,
    Attachment, AttachmentName, BackgroundPayload, BranchName, CommitMessage, ContentPreview,
    ControlPayload, ExecuteCommand, ExecuteTimeout, ItemKind, ItemPayload, MessageContent, Mode,
    PolicyRuleChange, ProfileChoice, RulePattern, SetPolicy, StopScope, TimeoutChoice, Title,
    TurnMessage, TurnPayload, WorkingDir, WorkspacePayload,
};

use crate::{
    columns::{blob, bytes_from, int_from, optional_text_from, text_from},
    error::corrupt,
};

const ENTITY: SessionEntity = SessionEntity::WorkItem;

/// Reads the payload of an item of `kind`; a missing side row is corrupt.
pub(in crate::queue) async fn read_payload(
    conn: &mut SqliteConnection,
    item: ItemId,
    kind: ItemKind,
) -> StoreResult<ItemPayload> {
    let id = blob(&item);
    Ok(match kind {
        ItemKind::Turn => ItemPayload::Turn(TurnPayload::Turn(read_turn(conn, &id).await?)),
        ItemKind::Regenerate => {
            let turn = sqlx::query_scalar!(
                "SELECT turn_id FROM payload_regenerate WHERE item_id = ?1",
                id
            )
            .fetch_optional(&mut *conn)
            .await
            .sql(ENTITY)?
            .ok_or_else(missing)?;
            ItemPayload::Turn(TurnPayload::Regenerate {
                turn: bytes_from(&turn, ENTITY, "turn_id")?,
            })
        }
        ItemKind::EditAndResend => ItemPayload::Turn(read_edit(conn, &id).await?),
        ItemKind::SetPolicy => {
            ItemPayload::Turn(TurnPayload::SetPolicy(read_policy(conn, &id).await?))
        }
        ItemKind::SetActiveBranch => {
            let leaf = sqlx::query_scalar!(
                "SELECT leaf_turn_id FROM payload_set_active_branch WHERE item_id = ?1",
                id,
            )
            .fetch_optional(&mut *conn)
            .await
            .sql(ENTITY)?
            .ok_or_else(missing)?;
            ItemPayload::Turn(TurnPayload::SetActiveBranch {
                leaf: bytes_from(&leaf, ENTITY, "leaf_turn_id")?,
            })
        }
        ItemKind::Execute => ItemPayload::Workspace(read_execute(conn, &id).await?),
        ItemKind::Commit => {
            let message =
                sqlx::query_scalar!("SELECT message FROM payload_commit WHERE item_id = ?1", id)
                    .fetch_optional(&mut *conn)
                    .await
                    .sql(ENTITY)?
                    .ok_or_else(missing)?;
            ItemPayload::Workspace(WorkspacePayload::Commit {
                message: CommitMessage::new(message).stored(ENTITY, "commit_message")?,
            })
        }
        ItemKind::Apply => ItemPayload::Workspace(read_apply(conn, &id).await?),
        ItemKind::GenerateTitle => {
            let turn = sqlx::query_scalar!(
                "SELECT from_turn_id FROM payload_generate_title WHERE item_id = ?1",
                id,
            )
            .fetch_optional(&mut *conn)
            .await
            .sql(ENTITY)?
            .ok_or_else(missing)?;
            ItemPayload::Background(BackgroundPayload::GenerateTitle {
                from_turn: bytes_from(&turn, ENTITY, "from_turn_id")?,
            })
        }
        ItemKind::SetTitle => {
            let title =
                sqlx::query_scalar!("SELECT title FROM payload_set_title WHERE item_id = ?1", id)
                    .fetch_optional(&mut *conn)
                    .await
                    .sql(ENTITY)?
                    .ok_or_else(missing)?;
            ItemPayload::Control(ControlPayload::SetTitle(
                Title::new(title).stored(ENTITY, "title")?,
            ))
        }
        ItemKind::Stop => ItemPayload::Control(ControlPayload::Stop(read_stop(conn, &id).await?)),
    })
}

#[track_caller]
fn missing() -> session::Error {
    corrupt(ENTITY, "payload")
}

fn content_from(
    inline: Option<String>,
    digest: Option<Vec<u8>>,
    preview: Option<String>,
    len: i64,
) -> StoreResult<MessageContent> {
    match (inline, digest, preview) {
        (Some(text), None, None) => MessageContent::inline(text).stored(ENTITY, "content_inline"),
        (None, Some(digest), Some(preview)) => MessageContent::blob(
            bytes_from(&digest, ENTITY, "content_blob")?,
            ContentPreview::new(preview).stored(ENTITY, "content_preview")?,
            int_from(len, ENTITY, "content_len")?,
        )
        .stored(ENTITY, "content_len"),
        _ => Err(corrupt(ENTITY, "content")),
    }
}

async fn read_attachments(conn: &mut SqliteConnection, id: &[u8]) -> StoreResult<Vec<Attachment>> {
    let rows = sqlx::query!(
        "SELECT digest, name FROM payload_attachments WHERE item_id = ?1 ORDER BY ordinal",
        id,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter()
        .map(|row| {
            Ok(Attachment {
                digest: bytes_from(&row.digest, ENTITY, "digest")?,
                name: AttachmentName::new(row.name).stored(ENTITY, "attachment_name")?,
            })
        })
        .collect()
}

async fn read_turn(conn: &mut SqliteConnection, id: &[u8]) -> StoreResult<TurnMessage> {
    let row = sqlx::query!(
        "SELECT content_inline, content_blob, content_preview, content_len
         FROM payload_turn WHERE item_id = ?1",
        id,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?
    .ok_or_else(missing)?;
    let content = content_from(
        row.content_inline,
        row.content_blob,
        row.content_preview,
        row.content_len,
    )?;
    let attachments = read_attachments(conn, id).await?;
    TurnMessage::new(content, attachments).stored(ENTITY, "attachments")
}

async fn read_edit(conn: &mut SqliteConnection, id: &[u8]) -> StoreResult<TurnPayload> {
    let row = sqlx::query!(
        "SELECT turn_id, content_inline, content_blob, content_preview, content_len
         FROM payload_edit_and_resend WHERE item_id = ?1",
        id,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?
    .ok_or_else(missing)?;
    let content = content_from(
        row.content_inline,
        row.content_blob,
        row.content_preview,
        row.content_len,
    )?;
    let attachments = read_attachments(conn, id).await?;
    Ok(TurnPayload::EditAndResend {
        turn: bytes_from(&row.turn_id, ENTITY, "turn_id")?,
        message: TurnMessage::new(content, attachments).stored(ENTITY, "attachments")?,
    })
}

async fn read_policy(conn: &mut SqliteConnection, id: &[u8]) -> StoreResult<SetPolicy> {
    let row = sqlx::query!(
        "SELECT mode, default_profile, default_profile_id, approval_timeout, approval_timeout_ms
         FROM payload_set_policy WHERE item_id = ?1",
        id,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?
    .ok_or_else(missing)?;
    let profile = match (
        row.default_profile.as_str(),
        row.default_profile_id.as_deref(),
    ) {
        ("keep", None) => ProfileChoice::Keep,
        ("clear", None) => ProfileChoice::Clear,
        ("set", Some(profile)) => {
            ProfileChoice::Set(bytes_from(profile, ENTITY, "default_profile_id")?)
        }
        _ => return Err(corrupt(ENTITY, "default_profile")),
    };
    let timeout = match (row.approval_timeout.as_str(), row.approval_timeout_ms) {
        ("keep", None) => TimeoutChoice::Keep,
        ("clear", None) => TimeoutChoice::Clear,
        ("set", Some(millis)) => TimeoutChoice::Set(
            ApprovalTimeout::from_millis(int_from(millis, ENTITY, "approval_timeout_ms")?)
                .stored(ENTITY, "approval_timeout_ms")?,
        ),
        _ => return Err(corrupt(ENTITY, "approval_timeout")),
    };
    let rules = sqlx::query!(
        "SELECT op, tool_name, effect, matcher, pattern, rule_id
         FROM payload_set_policy_rules WHERE item_id = ?1 ORDER BY ordinal",
        id,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    let rules = rules
        .into_iter()
        .map(|row| {
            match (
                row.op.as_str(),
                row.tool_name,
                row.effect.as_deref(),
                row.matcher.as_deref(),
                row.pattern,
                row.rule_id.as_deref(),
            ) {
                ("add", Some(tool), Some(effect), Some(matcher), Some(pattern), None) => {
                    Ok(PolicyRuleChange::Add(AllowRuleSpec {
                        tool: AllowRuleTool::new(tool).stored(ENTITY, "tool_name")?,
                        effect: text_from(effect, ENTITY, "effect")?,
                        matcher: matcher_from(matcher, pattern)?,
                    }))
                }
                ("remove", None, None, None, None, Some(rule)) => Ok(PolicyRuleChange::Remove(
                    bytes_from(rule, ENTITY, "rule_id")?,
                )),
                _ => Err(corrupt(ENTITY, "policy_rule")),
            }
        })
        .collect::<StoreResult<Vec<_>>>()?;
    let mode: Option<Mode> = optional_text_from(row.mode.as_deref(), ENTITY, "mode")?;
    SetPolicy::new(mode, profile, timeout, rules).stored(ENTITY, "policy_rules")
}

fn matcher_from(matcher: &str, pattern: String) -> StoreResult<AllowMatcher> {
    let pattern_value = |pattern| RulePattern::new(pattern).stored(ENTITY, "pattern");
    match matcher {
        "any" if pattern.is_empty() => Ok(AllowMatcher::Any),
        "argv_prefix" => Ok(AllowMatcher::ArgvPrefix(pattern_value(pattern)?)),
        "path_glob" => Ok(AllowMatcher::PathGlob(pattern_value(pattern)?)),
        _ => Err(corrupt(ENTITY, "matcher")),
    }
}

async fn read_execute(conn: &mut SqliteConnection, id: &[u8]) -> StoreResult<WorkspacePayload> {
    let row = sqlx::query!(
        "SELECT argv, cwd, timeout_ms FROM payload_execute WHERE item_id = ?1",
        id
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?
    .ok_or_else(missing)?;
    let args: Vec<String> = serde_base::decode_strict(&row.argv).stored(ENTITY, "argv")?;
    Ok(WorkspacePayload::Execute(ExecuteCommand {
        argv: Argv::new(args).stored(ENTITY, "argv")?,
        cwd: WorkingDir::new(row.cwd).stored(ENTITY, "cwd")?,
        timeout: ExecuteTimeout::from_millis(int_from(row.timeout_ms, ENTITY, "timeout_ms")?)
            .stored(ENTITY, "timeout_ms")?,
    }))
}

async fn read_apply(conn: &mut SqliteConnection, id: &[u8]) -> StoreResult<WorkspacePayload> {
    let row = sqlx::query!(
        "SELECT target_branch, strategy FROM payload_apply WHERE item_id = ?1",
        id
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?
    .ok_or_else(missing)?;
    let target = match row.target_branch {
        None => ApplyTarget::DefaultBranch,
        Some(branch) => {
            ApplyTarget::Branch(BranchName::new(branch).stored(ENTITY, "target_branch")?)
        }
    };
    let strategy: ApplyStrategy = text_from(&row.strategy, ENTITY, "strategy")?;
    Ok(WorkspacePayload::Apply { target, strategy })
}

async fn read_stop(conn: &mut SqliteConnection, id: &[u8]) -> StoreResult<StopScope> {
    let row = sqlx::query!(
        "SELECT scope, target_item_id FROM payload_stop WHERE item_id = ?1",
        id
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?
    .ok_or_else(missing)?;
    match (row.scope.as_str(), row.target_item_id.as_deref()) {
        ("running_turn", None) => Ok(StopScope::RunningTurn),
        ("item", Some(target)) => Ok(StopScope::Item(bytes_from(
            target,
            ENTITY,
            "target_item_id",
        )?)),
        ("everything", None) => Ok(StopScope::Everything),
        _ => Err(corrupt(ENTITY, "scope")),
    }
}
