//! Attention feed entries to view entries.
use crate::prelude::*;

use id_base::MasterId;
use protocol::AttentionEntryW;

use crate::error::timestamp;
use crate::view::{
    ApprovalState, AttentionEntry, AttentionState, Effects, FailureClass, ResolvedApprovalView,
};
use crate::wire::inbound::actor;

/// Converts one entry. An unknown state tag is kept; a malformed known one fails.
pub(crate) fn attention_entry(
    master: MasterId,
    entry: AttentionEntryW,
) -> Result<AttentionEntry, Error> {
    let state = match protocol::AttentionState::from_open(&entry.state).map_err(|error| {
        client_state_err!(
            Invalid {
                field: "attention.state"
            },
            "attention state is malformed",
            error
        )
    })? {
        Some(protocol::AttentionState::None) => AttentionState::None,
        Some(protocol::AttentionState::AwaitingApproval {
            approval_id,
            count,
            tool,
            args_preview,
        }) => AttentionState::AwaitingApproval {
            approval: approval_id,
            count,
            tool,
            args_preview,
        },
        Some(protocol::AttentionState::PlanReady {
            plan_id,
            turn_id,
            title,
        }) => AttentionState::PlanReady {
            plan: plan_id,
            turn: turn_id,
            title,
        },
        Some(protocol::AttentionState::AwaitingChoice {
            choice_id,
            old_model,
            new_model,
        }) => AttentionState::AwaitingChoice {
            choice: choice_id,
            old_model,
            new_model,
        },
        Some(protocol::AttentionState::TurnFinished { turn_id }) => {
            AttentionState::TurnFinished { turn: turn_id }
        }
        Some(protocol::AttentionState::TurnFailed { turn_id, class }) => {
            AttentionState::TurnFailed {
                turn: turn_id,
                class: FailureClass::from_code(class.get()),
            }
        }
        Some(protocol::AttentionState::Interrupted { item_id, effects }) => {
            AttentionState::Interrupted {
                item: item_id,
                effects: Effects::from_code(effects.get()),
            }
        }
        None => AttentionState::Unknown(entry.state.tag),
    };
    Ok(AttentionEntry {
        session: Q::new(master, entry.session_id),
        project: entry.project_id,
        seq: entry.seq,
        at: timestamp("attention.at_ms", entry.at_ms)?,
        state,
        resolved: entry.resolved.map(|resolved| ResolvedApprovalView {
            approval: resolved.approval_id,
            state: ApprovalState::from_code(resolved.outcome.get()),
            by: resolved.by.map(actor),
        }),
    })
}
