//! The status line: connection, session status and the running turn's phase.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_runtime::ClientSnapshot;
use client_runtime::re_exports::MasterId;
use client_state::re_exports::SessionId;
use client_state::view::{MasterPhase, Q, SessionStatus, TurnState};

/// One line describing where the shown session stands.
pub(crate) fn status_line(
    snapshot: &ClientSnapshot,
    master: MasterId,
    session: Q<SessionId>,
) -> String {
    let connection = snapshot.connection(master);
    let label = connection.map_or("master", |view| view.label.as_str());
    let phase = connection.map_or("unknown", |view| phase_text(view.phase));
    let mut parts = vec![format!("{label}: {phase}")];
    if let Some(view) = snapshot.session(session) {
        if !view.title.is_empty() {
            parts.push(view.title.clone());
        }
        let running = view
            .active_turns()
            .last()
            .and_then(|turn| match &turn.state {
                TurnState::Running {
                    phase: Some(phase), ..
                } => Some(phase.to_string()),
                _ => None,
            });
        match (view.status, running) {
            (SessionStatus::Running, Some(phase)) => parts.push(format!("running: {phase}")),
            (status, _) => parts.push(status.to_string()),
        }
        if view.status == SessionStatus::Running {
            parts.push(String::from("Esc stop · Alt-Enter steer"));
        }
    }
    parts.join(" · ")
}

const fn phase_text(phase: MasterPhase) -> &'static str {
    match phase {
        MasterPhase::Disconnected => "disconnected",
        MasterPhase::Connecting | MasterPhase::Handshaking | MasterPhase::Negotiating => {
            "connecting"
        }
        MasterPhase::PairingRequired | MasterPhase::Pairing => "pairing",
        MasterPhase::Ready => "connected",
        MasterPhase::Backoff { .. } => "reconnecting",
        MasterPhase::Revoked => "revoked",
        MasterPhase::VersionMismatch { .. } => "incompatible",
        MasterPhase::WrongMaster => "wrong master",
        _ => "unknown",
    }
}
