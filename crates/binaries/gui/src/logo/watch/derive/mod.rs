//! Pure readings of the app model in the logo's vocabulary.
use crate::prelude::*;

use client_logo::{
    Action, Answer, ApprovalKey, Link, Mode, Object, Pending, Reason, SessionKey, Trust,
};
use client_present::ToolKind;
use client_state::re_exports::{ApprovalId, SessionId};
use client_state::view::{
    ApprovalCardState, ApprovalDecision, ApprovalOutcome, AttentionState, FailureClass,
    MasterPhase, Permission, Q,
};

use crate::app::{App, LinkDown};

pub(super) fn session_key(session: Q<SessionId>) -> SessionKey {
    SessionKey(u128::from_be_bytes(*session.id().as_bytes()))
}

/// Down once a master the focused session depends on gave up; connecting keeps `last`.
pub(super) fn link(app: &App, last: Link) -> Link {
    if matches!(app.link, crate::app::Link::Down(LinkDown::Stopped)) {
        return Link::Down;
    }
    let focused = app.active.map(|id| id.master());
    let mut masters = app
        .model
        .masters
        .iter()
        .filter(|row| focused.is_none_or(|id| row.id == id))
        .map(|row| match row.phase {
            MasterPhase::Ready => Some(Link::Up),
            MasterPhase::Disconnected
            | MasterPhase::Backoff { .. }
            | MasterPhase::PairingRequired
            | MasterPhase::Revoked
            | MasterPhase::VersionMismatch { .. }
            | MasterPhase::WrongMaster => Some(Link::Down),
            MasterPhase::Connecting
            | MasterPhase::Handshaking
            | MasterPhase::Negotiating
            | MasterPhase::Pairing => None,
        })
        .peekable();
    if masters.peek().is_none() {
        return Link::Up;
    }
    let mut down = true;
    for phase in masters {
        match phase {
            Some(Link::Up) => return Link::Up,
            Some(Link::Down) => {}
            None => down = false,
        }
    }
    if down { Link::Down } else { last }
}

/// The focused session's permissions, once read.
pub(super) fn trust(app: &App) -> Option<Trust> {
    let permissions = app.session_permissions()?;
    Some(
        if permissions.edit == Permission::Allow && permissions.run_commands == Permission::Allow {
            Trust::Root
        } else {
            Trust::Ask
        },
    )
}

pub(super) fn mode(app: &App) -> Mode {
    use client_state::view::Mode as View;
    let mode = app.active.and_then(|id| {
        let own = app.model.transcript(id).map(|view| view.mode);
        app.catalog.overrides(id).mode.or(own)
    });
    match mode {
        Some(View::Plan) => Mode::Plan,
        Some(View::Ask) => Mode::ReadOnly,
        Some(View::Agent | View::Unknown(_)) | None => Mode::Agent,
    }
}

fn action(tool: &str, args: &str) -> Action {
    let subject = client_present::args_subject(tool, args);
    match client_present::tool_kind(tool) {
        ToolKind::Run => Action::Run(Object::program(&subject)),
        ToolKind::Edit => Action::Edit(Object::file(&subject)),
        ToolKind::Write => Action::Write(Object::file(&subject)),
        ToolKind::Read | ToolKind::Search | ToolKind::Find | ToolKind::Script | ToolKind::Other => {
            Action::Tool(Object::tool(tool))
        }
    }
}

/// The approval that has waited longest on any master.
pub(super) fn oldest_approval(app: &App) -> Option<(Q<SessionId>, ApprovalId, Pending)> {
    app.model
        .attention
        .awaiting_approval()
        .filter_map(|entry| {
            if let AttentionState::AwaitingApproval {
                approval,
                tool,
                args_preview,
                ..
            } = &entry.state
            {
                Some((entry, *approval, tool, args_preview))
            } else {
                None
            }
        })
        .min_by_key(|(entry, ..)| entry.at)
        .map(|(entry, approval, tool, args)| {
            let pending = Pending {
                key: ApprovalKey(u128::from_be_bytes(*approval.as_bytes())),
                action: action(tool, args),
            };
            (entry.session, approval, pending)
        })
}

pub(super) const fn decided(decision: &ApprovalDecision) -> Answer {
    match decision {
        ApprovalDecision::Approve => Answer::Yes,
        ApprovalDecision::Deny { .. } => Answer::No,
    }
}

/// How an approval was really answered, from whichever device; `None` if not by a yes or no.
pub(super) fn resolved(
    app: &App,
    (session, approval): (Q<SessionId>, ApprovalId),
) -> Option<Answer> {
    let listed = app
        .model
        .attention
        .entries
        .iter()
        .filter(|entry| entry.session == session)
        .filter_map(|entry| entry.resolved)
        .find(|resolved| resolved.approval == approval)
        .and_then(|resolved| resolved.state.outcome())
        .and_then(answer);
    listed.or_else(|| {
        let view = app.model.transcript(session)?;
        let card = view
            .turns
            .iter()
            .flat_map(|turn| turn.tool_calls())
            .filter_map(|call| call.approval.as_ref())
            .find(|card| card.id == approval)?;
        match &card.state {
            ApprovalCardState::Resolved(resolution) => answer(resolution.outcome),
            ApprovalCardState::Pending => None,
        }
    })
}

/// A yes or a no; a timeout or a stop is neither.
const fn answer(outcome: ApprovalOutcome) -> Option<Answer> {
    match outcome {
        ApprovalOutcome::Approved => Some(Answer::Yes),
        ApprovalOutcome::Denied => Some(Answer::No),
        ApprovalOutcome::TimedOut
        | ApprovalOutcome::CancelledByStop
        | ApprovalOutcome::Interrupted
        | ApprovalOutcome::Unknown(_) => None,
    }
}

const fn reason(class: FailureClass) -> Reason {
    match class {
        FailureClass::ProviderTimeout => Reason::TimedOut,
        FailureClass::ProviderRateLimited => Reason::RateLimited,
        FailureClass::ProviderUnavailable => Reason::Unavailable,
        FailureClass::ProviderAuth => Reason::KeyRejected,
        FailureClass::ContextTooLarge => Reason::ContextFull,
        FailureClass::ProviderInvalidResponse
        | FailureClass::ProviderInvalidRequest
        | FailureClass::NoProfile
        | FailureClass::TurnBudgetExceeded
        | FailureClass::WorkspaceError
        | FailureClass::WorkspaceBusy
        | FailureClass::ResourceBusy
        | FailureClass::Internal
        | FailureClass::Rejected
        | FailureClass::ProviderBilling
        | FailureClass::ProviderModelUnavailable
        | FailureClass::OutputLimit
        | FailureClass::ContentFilter
        | FailureClass::SummaryFailed
        | FailureClass::Unknown(_) => Reason::Unknown,
    }
}

/// Turns that failed after `since_millis`, keyed so each is reported once.
pub(super) fn failures(
    app: &App,
    since_millis: i64,
) -> impl Iterator<Item = ((Q<SessionId>, u64), Reason)> {
    app.model
        .attention
        .entries
        .iter()
        .filter(move |entry| entry.at.unix_millis() >= since_millis)
        .filter_map(|entry| {
            if let AttentionState::TurnFailed { class, .. } = entry.state {
                Some(((entry.session, entry.seq), reason(class)))
            } else {
                None
            }
        })
}
