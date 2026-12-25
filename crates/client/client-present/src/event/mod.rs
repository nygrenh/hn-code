//! User-visible notifications from client events.
use crate::prelude::*;

use client_state::view::{ClientEvent, Notification, NotifyKind};

use crate::{effects, failure_class};

/// Describe an attention notification without choosing whether to show it or ring.
pub fn notification(notification: &Notification) -> Wording {
    match &notification.kind {
        NotifyKind::AwaitingApproval { tool, count, .. } => {
            let detail = if *count > 1 {
                crate::waiting_for_approval(*count)
            } else {
                format!("Requested tool: {tool}")
            };
            Wording::label("Waiting for approval").with_detail(detail)
        }
        NotifyKind::AwaitingChoice { new_model, .. } => {
            Wording::label(crate::choice_waiting()).with_detail(crate::choice_reason(new_model))
        }
        NotifyKind::PlanReady { title, .. } => {
            Wording::label(crate::plan_ready()).with_detail(title.clone())
        }
        NotifyKind::TurnFinished { .. } => Wording::label("Finished"),
        NotifyKind::TurnFailed { class, .. } => failure_class(*class, None),
        NotifyKind::Interrupted {
            effects: impact, ..
        } => Wording::label("Work was interrupted").with_detail(effects(*impact).headline),
    }
}

/// A standalone notice for a client event, when it needs one.
pub fn client_event(event: &ClientEvent) -> Option<Wording> {
    let wording = match event {
        ClientEvent::PairingRequired { .. } => {
            Wording::label("Pair this device to connect").with_next(NextStep::Pair)
        }
        ClientEvent::PairingFailed { .. } => {
            Wording::label("The master refused the invitation").with_next(NextStep::Pair)
        }
        ClientEvent::OutboxVolatile { .. } => Wording::label("Pending changes are held in memory")
            .with_detail("Keep the app open until the master confirms them."),
        ClientEvent::IntegrityFailed { .. } => {
            Wording::label("Session history could not be verified")
        }
        ClientEvent::UpgradeRequired { .. } | ClientEvent::UpgradeRequiredByFrame { .. } => {
            Wording::label("A newer app version is required").with_next(NextStep::UpdateApp)
        }
        ClientEvent::SessionGone { .. } => {
            Wording::label("The master stopped sending session updates")
                .with_next(NextStep::Refresh)
        }
        ClientEvent::Protocol { .. } => Wording::label("The master sent an unexpected message"),
        ClientEvent::Notify(notice) => notification(notice),
        ClientEvent::Connection { .. }
        | ClientEvent::Paired { .. }
        | ClientEvent::CacheLoaded { .. }
        | ClientEvent::Intent { .. }
        | ClientEvent::SessionListChanged { .. }
        | ClientEvent::Session { .. }
        | ClientEvent::Attention { .. }
        | ClientEvent::QueueChanged { .. } => return None,
    };
    Some(wording)
}
