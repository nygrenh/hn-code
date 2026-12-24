//! Turn-lane and background `Enqueue*` requests beyond a plain turn.
use crate::prelude::*;

use id_base::TurnId;
use protocol::WireError;
use session_runtime::EnqueueRequest;
use work_queue::{
    ApprovalTimeout, BackgroundPayload, Delivery, EnqueueCommand, ItemPayload, Lane, LaneKey,
    PolicyRuleChange, ProfileChoice, SelectContextRoot, SetPolicy, SummaryFocus, TimeoutChoice,
    TurnOverrides, TurnPayload,
};

use super::{allow_rule, check, mode, overrides, turn_message, turn_request};
use crate::wire::errors::malformed_request;

/// The background lane `GenerateTitle` runs in.
const TITLE_LANE: &str = "title";

pub(crate) fn regenerate(
    body: &protocol::EnqueueRegenerate,
    by: work_queue::Actor,
) -> Result<EnqueueRequest, WireError> {
    turn_request(
        TurnPayload::Regenerate {
            turn: body.item.turn_id,
        },
        overrides(body.item.overrides)?,
        Delivery::NextTurn,
        by,
        body.idempotency_key,
    )
}

pub(crate) fn edit_and_resend(
    body: &protocol::EnqueueEditAndResend,
    by: work_queue::Actor,
) -> Result<EnqueueRequest, WireError> {
    let item = &body.item;
    turn_request(
        TurnPayload::EditAndResend {
            turn: item.turn_id,
            message: turn_message(&item.content, &item.attachments)?,
        },
        overrides(item.overrides)?,
        Delivery::NextTurn,
        by,
        body.idempotency_key,
    )
}

pub(crate) fn set_active_branch(
    body: &protocol::EnqueueSetActiveBranch,
    by: work_queue::Actor,
) -> Result<EnqueueRequest, WireError> {
    turn_request(
        TurnPayload::SetActiveBranch {
            leaf: body.item.leaf_turn_id,
        },
        TurnOverrides::default(),
        Delivery::NextTurn,
        by,
        body.idempotency_key,
    )
}

pub(crate) fn summarise(
    body: &protocol::EnqueueSummarise,
    by: work_queue::Actor,
) -> Result<EnqueueRequest, WireError> {
    let focus = body.item.focus.as_deref().map(SummaryFocus::new);
    let focus = check("focus", focus.transpose())?;
    turn_request(
        TurnPayload::Summarise { focus },
        TurnOverrides::default(),
        Delivery::NextTurn,
        by,
        body.idempotency_key,
    )
}

pub(crate) fn select_context_root(
    body: &protocol::EnqueueSelectContextRoot,
    by: work_queue::Actor,
) -> Result<EnqueueRequest, WireError> {
    turn_request(
        TurnPayload::SelectContextRoot(SelectContextRoot {
            turn: body.item.turn_id,
            root: body.item.context_root_id,
        }),
        TurnOverrides::default(),
        Delivery::NextTurn,
        by,
        body.idempotency_key,
    )
}

pub(crate) fn set_policy(
    body: &protocol::EnqueueSetPolicy,
    by: work_queue::Actor,
) -> Result<EnqueueRequest, WireError> {
    let item = &body.item;
    let default_profile = match item.default_profile {
        protocol::ProfileChoice::Keep => ProfileChoice::Keep,
        protocol::ProfileChoice::Set(profile) => ProfileChoice::Set(profile),
        protocol::ProfileChoice::Clear => ProfileChoice::Clear,
    };
    let approval_timeout = match item.approval_timeout {
        protocol::TimeoutChoice::Keep => TimeoutChoice::Keep,
        protocol::TimeoutChoice::Unlimited => TimeoutChoice::Clear,
        protocol::TimeoutChoice::Set(seconds) => TimeoutChoice::Set(check(
            "approval_timeout",
            ApprovalTimeout::from_millis(u64::from(seconds).saturating_mul(1_000)),
        )?),
    };
    let mut rules = item
        .add_rules
        .iter()
        .map(|spec| allow_rule(spec, "add_rules").map(PolicyRuleChange::Add))
        .collect::<Result<Vec<_>, WireError>>()?;
    rules.extend(
        item.remove_rules
            .iter()
            .copied()
            .map(PolicyRuleChange::Remove),
    );
    let policy = check(
        "item",
        SetPolicy::new(
            item.mode.map(mode).transpose()?,
            default_profile,
            approval_timeout,
            rules,
        ),
    )?;
    turn_request(
        TurnPayload::SetPolicy(policy),
        TurnOverrides::default(),
        Delivery::NextTurn,
        by,
        body.idempotency_key,
    )
}

/// `GenerateTitle` from `from_turn`, the session's active leaf.
pub(crate) fn generate_title(
    from_turn: TurnId,
    by: work_queue::Actor,
    key: id_base::IdempotencyKey,
) -> Result<EnqueueRequest, WireError> {
    let lane = LaneKey::try_from(TITLE_LANE).map_err(|_invalid| malformed_request("lane"))?;
    let command = check(
        "item",
        EnqueueCommand::new(
            Lane::Background(lane),
            ItemPayload::Background(BackgroundPayload::GenerateTitle { from_turn }),
            TurnOverrides::default(),
            Delivery::NextTurn,
        ),
    )?;
    Ok(EnqueueRequest {
        command,
        by,
        key,
        uploads: Vec::new(),
    })
}
