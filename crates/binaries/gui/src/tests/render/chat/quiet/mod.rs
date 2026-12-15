//! Green and amber are kept for what needs noticing; routine outcomes are neutral.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{DeviceId, RuleId, Timestamp};
use client_state::view::{
    Actor, ApprovalCardState, ApprovalOutcome, ApprovalResolution, AttentionState, ToolStatus,
};

use crate::theme::Pal;
use crate::ui::Tone;

fn resolved(outcome: ApprovalOutcome) -> ApprovalCardState {
    ApprovalCardState::Resolved(ApprovalResolution {
        outcome,
        by: Actor::Device(DeviceId::from_bytes([1; 32])),
        reason: None,
        remember_rule: None::<RuleId>,
        at: Timestamp::UNIX_EPOCH,
    })
}

#[test]
fn a_finished_tool_call_is_neutral_not_green() {
    let (tone, _) = crate::conversation::tool::status_look(ToolStatus::Ok);
    assert_eq!(tone, Tone::Neutral);
    let (tone, _) = crate::conversation::tool::status_look(ToolStatus::Error);
    assert_eq!(tone, Tone::Danger);
}

#[test]
fn an_approved_caption_is_muted_and_a_denied_one_is_red() {
    for dark in [false, true] {
        let p = Pal::new(dark);
        let approved = crate::approvals::caption_color(p, &resolved(ApprovalOutcome::Approved));
        assert_eq!(approved, p.muted);
        assert_ne!(approved, p.green);
        let denied = crate::approvals::caption_color(p, &resolved(ApprovalOutcome::Denied));
        assert_eq!(denied, p.red);
    }
}

#[test]
fn only_a_waiting_approval_in_activity_is_amber() {
    let p = Pal::new(true);
    let finished = AttentionState::TurnFinished {
        turn: client_state::re_exports::TurnId::from_bytes([3; 16]),
    };
    let color = |state: &AttentionState| {
        let ctx = super::super::harness::context(iced::Size::new(900.0, 600.0), true, 1.0);
        crate::approvals::status_color(ctx, state)
    };
    assert_eq!(color(&finished), p.faint);
    assert_ne!(color(&finished), p.amber);
    assert_eq!(color(&AttentionState::None), p.faint);
}
