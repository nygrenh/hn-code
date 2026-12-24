//! The `payload_*` side tables: exactly one row of the matching kind per item.
use crate::prelude::*;

use id_base::ItemId;
use work_queue::{
    BackgroundPayload, CarryOutPlan, ControlPayload, ExecuteCommand, ItemPayload, MessageContent,
    PlanNote, PolicyRuleChange, ProfileChoice, SetPolicy, StopScope, SummaryFocus, TimeoutChoice,
    TurnMessage, TurnPayload,
};

use crate::{
    columns::{blob, int, optional_blob},
    error::invalid,
    projection::matcher_columns as projection_matcher_columns,
};

pub(super) use read::read_payload;

mod read;

const ENTITY: SessionEntity = SessionEntity::WorkItem;

struct ContentColumns<'a> {
    inline: Option<&'a str>,
    blob: Option<Vec<u8>>,
    preview: Option<&'a str>,
    media_type: Option<&'a str>,
    len: i64,
}

impl<'a> TryFrom<&'a MessageContent> for ContentColumns<'a> {
    type Error = session::Error;

    fn try_from(content: &'a MessageContent) -> StoreResult<Self> {
        Ok(match content {
            MessageContent::Inline(text) => Self {
                inline: Some(text.as_str()),
                blob: None,
                preview: None,
                media_type: None,
                len: int(text.as_str().len() as u64, "content_len")?,
            },
            MessageContent::Blob {
                digest,
                preview,
                len,
                media_type,
            } => Self {
                inline: None,
                blob: Some(blob(digest)),
                preview: Some(preview.as_str()),
                media_type: Some(media_type.as_str()),
                len: int(*len, "content_len")?,
            },
        })
    }
}

/// Inserts the payload rows of one item.
pub(super) async fn insert_payload(
    conn: &mut SqliteConnection,
    item: ItemId,
    payload: &ItemPayload,
) -> StoreResult<()> {
    let id = blob(&item);
    match payload {
        ItemPayload::Turn(TurnPayload::Turn(message)) => insert_turn(conn, &id, message).await,
        ItemPayload::Turn(TurnPayload::Regenerate { turn }) => {
            let turn = blob(turn);
            sqlx::query!(
                "INSERT INTO payload_regenerate (item_id, turn_id) VALUES (?1, ?2)",
                id,
                turn,
            )
            .execute(&mut *conn)
            .await
            .sql(ENTITY)?;
            Ok(())
        }
        ItemPayload::Turn(TurnPayload::EditAndResend { turn, message }) => {
            let turn = blob(turn);
            let content = ContentColumns::try_from(message.content())?;
            sqlx::query!(
                "INSERT INTO payload_edit_and_resend
                   (item_id, turn_id, content_inline, content_blob, content_preview, content_len, content_media_type)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                id,
                turn,
                content.inline,
                content.blob,
                content.preview,
                content.len,
                content.media_type,
            )
            .execute(&mut *conn)
            .await
            .sql(ENTITY)?;
            insert_attachments(conn, &id, message).await
        }
        ItemPayload::Turn(TurnPayload::SetPolicy(policy)) => insert_policy(conn, &id, policy).await,
        ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf }) => {
            let leaf = blob(leaf);
            sqlx::query!(
                "INSERT INTO payload_set_active_branch (item_id, leaf_turn_id) VALUES (?1, ?2)",
                id,
                leaf,
            )
            .execute(&mut *conn)
            .await
            .sql(ENTITY)?;
            Ok(())
        }
        ItemPayload::Turn(TurnPayload::CarryOutPlan(work)) => {
            insert_carry_out_plan(conn, &id, work).await
        }
        ItemPayload::Turn(TurnPayload::Summarise { focus }) => {
            let focus = focus.as_ref().map(SummaryFocus::as_str);
            sqlx::query!(
                "INSERT INTO payload_summarise (item_id, focus) VALUES (?1, ?2)",
                id,
                focus,
            )
            .execute(&mut *conn)
            .await
            .sql(ENTITY)?;
            Ok(())
        }
        ItemPayload::Turn(TurnPayload::SelectContextRoot(select)) => {
            let turn = blob(&select.turn);
            let root = optional_blob(select.root.as_ref());
            sqlx::query!(
                "INSERT INTO payload_select_context_root (item_id, turn_id, root_id)
                 VALUES (?1, ?2, ?3)",
                id,
                turn,
                root,
            )
            .execute(&mut *conn)
            .await
            .sql(ENTITY)?;
            Ok(())
        }
        ItemPayload::Workspace(command) => insert_execute(conn, &id, command).await,
        ItemPayload::Background(BackgroundPayload::GenerateTitle { from_turn }) => {
            let turn = blob(from_turn);
            sqlx::query!(
                "INSERT INTO payload_generate_title (item_id, from_turn_id) VALUES (?1, ?2)",
                id,
                turn,
            )
            .execute(&mut *conn)
            .await
            .sql(ENTITY)?;
            Ok(())
        }
        ItemPayload::Control(ControlPayload::SetTitle(title)) => {
            let title = title.as_str();
            sqlx::query!(
                "INSERT INTO payload_set_title (item_id, title) VALUES (?1, ?2)",
                id,
                title,
            )
            .execute(&mut *conn)
            .await
            .sql(ENTITY)?;
            Ok(())
        }
        ItemPayload::Control(ControlPayload::Stop(scope)) => {
            let (scope, target) = match scope {
                StopScope::RunningTurn => ("running_turn", None),
                StopScope::Item(target) => ("item", Some(target)),
                StopScope::Everything => ("everything", None),
            };
            let target = optional_blob(target);
            sqlx::query!(
                "INSERT INTO payload_stop (item_id, scope, target_item_id) VALUES (?1, ?2, ?3)",
                id,
                scope,
                target,
            )
            .execute(&mut *conn)
            .await
            .sql(ENTITY)?;
            Ok(())
        }
    }
}

async fn insert_turn(
    conn: &mut SqliteConnection,
    id: &[u8],
    message: &TurnMessage,
) -> StoreResult<()> {
    let content = ContentColumns::try_from(message.content())?;
    sqlx::query!(
        "INSERT INTO payload_turn (item_id, content_inline, content_blob, content_preview, content_len, content_media_type)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        id,
        content.inline,
        content.blob,
        content.preview,
        content.len,
        content.media_type,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    insert_attachments(conn, id, message).await
}

async fn insert_carry_out_plan(
    conn: &mut SqliteConnection,
    id: &[u8],
    work: &CarryOutPlan,
) -> StoreResult<()> {
    let plan = blob(&work.plan);
    let leaf = blob(&work.leaf);
    let start = work.start.as_str();
    let note = work.note.as_ref().map(PlanNote::as_str);
    sqlx::query!(
        "INSERT INTO payload_carry_out_plan (item_id, plan_id, leaf_turn_id, start, note)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        id,
        plan,
        leaf,
        start,
        note,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

async fn insert_attachments(
    conn: &mut SqliteConnection,
    id: &[u8],
    message: &TurnMessage,
) -> StoreResult<()> {
    for (ordinal, attachment) in message.attachments().iter().enumerate() {
        let ordinal = int(ordinal as u64, "ordinal")?;
        let digest = blob(&attachment.digest);
        let name = attachment.name.as_str();
        let size = int(attachment.size, "attachment_size")?;
        let media_type = attachment.media_type.as_str();
        sqlx::query!(
            "INSERT INTO payload_attachments (item_id, ordinal, digest, name, size, media_type) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            id,
            ordinal,
            digest,
            name,
            size,
            media_type,
        )
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    }
    Ok(())
}

async fn insert_policy(
    conn: &mut SqliteConnection,
    id: &[u8],
    policy: &SetPolicy,
) -> StoreResult<()> {
    let mode = policy.mode().map(work_queue::Mode::as_str);
    let (profile, profile_id) = match policy.default_profile() {
        ProfileChoice::Keep => ("keep", None),
        ProfileChoice::Clear => ("clear", None),
        ProfileChoice::Set(profile) => ("set", Some(blob(&profile))),
    };
    let (timeout, timeout_ms) = match policy.approval_timeout() {
        TimeoutChoice::Keep => ("keep", None),
        TimeoutChoice::Clear => ("clear", None),
        TimeoutChoice::Set(timeout) => (
            "set",
            Some(
                i64::try_from(timeout.as_millis())
                    .map_err(|_range| invalid("approval_timeout_ms"))?,
            ),
        ),
    };
    sqlx::query!(
        "INSERT INTO payload_set_policy
           (item_id, mode, default_profile, default_profile_id, approval_timeout, approval_timeout_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        id,
        mode,
        profile,
        profile_id,
        timeout,
        timeout_ms,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    for (ordinal, change) in policy.rules().iter().enumerate() {
        let ordinal = int(ordinal as u64, "ordinal")?;
        match change {
            PolicyRuleChange::Add(rule) => {
                let tool = rule.tool.as_str();
                let effect = rule.effect.as_str();
                let (matcher, pattern) = projection_matcher_columns(&rule.matcher);
                let environment = optional_blob(rule.environment.as_ref());
                sqlx::query!(
                    "INSERT INTO payload_set_policy_rules
                       (item_id, ordinal, op, tool_name, effect, matcher, pattern, environment)
                     VALUES (?1, ?2, 'add', ?3, ?4, ?5, ?6, ?7)",
                    id,
                    ordinal,
                    tool,
                    effect,
                    matcher,
                    pattern,
                    environment,
                )
                .execute(&mut *conn)
                .await
                .sql(ENTITY)?;
            }
            PolicyRuleChange::Remove(rule) => {
                let rule = blob(rule);
                sqlx::query!(
                    "INSERT INTO payload_set_policy_rules (item_id, ordinal, op, rule_id)
                     VALUES (?1, ?2, 'remove', ?3)",
                    id,
                    ordinal,
                    rule,
                )
                .execute(&mut *conn)
                .await
                .sql(ENTITY)?;
            }
        }
    }
    Ok(())
}

async fn insert_execute(
    conn: &mut SqliteConnection,
    id: &[u8],
    command: &ExecuteCommand,
) -> StoreResult<()> {
    let argv =
        serde_base::encode(&command.argv.as_slice().to_vec()).map_err(|_encode| invalid("argv"))?;
    let cwd = command.cwd.as_str();
    let timeout = i64::from(command.timeout.as_millis());
    sqlx::query!(
        "INSERT INTO payload_execute (item_id, argv, cwd, timeout_ms) VALUES (?1, ?2, ?3, ?4)",
        id,
        argv,
        cwd,
        timeout,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

/// Deletes the payload rows of a replaced item. Only the message family is replaceable
/// across kinds; every table is cleared so that no stale row survives.
pub(super) async fn delete_payload(conn: &mut SqliteConnection, item: ItemId) -> StoreResult<()> {
    let id = blob(&item);
    sqlx::query!("DELETE FROM payload_turn WHERE item_id = ?1", id)
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM payload_attachments WHERE item_id = ?1", id)
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM payload_regenerate WHERE item_id = ?1", id)
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM payload_edit_and_resend WHERE item_id = ?1", id)
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM payload_set_policy WHERE item_id = ?1", id)
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!(
        "DELETE FROM payload_set_active_branch WHERE item_id = ?1",
        id
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    sqlx::query!("DELETE FROM payload_carry_out_plan WHERE item_id = ?1", id)
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM payload_summarise WHERE item_id = ?1", id)
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!(
        "DELETE FROM payload_select_context_root WHERE item_id = ?1",
        id
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    sqlx::query!("DELETE FROM payload_execute WHERE item_id = ?1", id)
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    sqlx::query!("DELETE FROM payload_generate_title WHERE item_id = ?1", id)
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    Ok(())
}
