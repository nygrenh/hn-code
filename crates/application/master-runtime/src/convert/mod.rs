//! Explicit conversions between session-side and catalog-side domain values.
use crate::prelude::*;

use catalog::{
    HeadSeq, QueuedCount, SessionErrorReason, SessionMode, SessionStatus, SessionSummary,
    SessionTitle, SummaryVersion, TitleSource,
};
use session::{ErrorReason, TitleOrigin};
use work_queue::{Mode, Title};

/// The catalog mirror of a committed `session_state` image.
///
/// # Errors
///
/// `Catalog` with `Invalid` when a value does not fit its catalog bound, for example a
/// queued count above the queue bound or a pending approval missing from the summary.
pub(crate) fn summary(from: &session::SessionSummary) -> Result<SessionSummary, Error> {
    let queued = u16::try_from(from.queued_count)
        .ok()
        .and_then(|count| QueuedCount::try_from(count).ok())
        .ok_or_else(|| invalid("queued_count"))?;
    Ok(SessionSummary {
        title: title(&from.title)?,
        title_source: match from.title_origin {
            TitleOrigin::None => TitleSource::None,
            TitleOrigin::Auto => TitleSource::Auto,
            TitleOrigin::User => TitleSource::User,
        },
        status: status(from)?,
        mode: mode(from.mode),
        default_profile: from.default_profile_id,
        queued,
        last_activity_at: from.last_activity_at,
        indexed_through: HeadSeq::try_from(from.head.seq().get())
            .map_err(|source| Error::catalog(source, "head seq out of range"))?,
        summary_version: SummaryVersion::try_from(from.summary_version)
            .map_err(|source| Error::catalog(source, "summary version out of range"))?,
    })
}

/// The catalog status, carrying what the session waits for.
fn status(from: &session::SessionSummary) -> Result<SessionStatus, Error> {
    let status = from.status;
    let (pending, count) = (from.pending_approval, from.pending_approval_count);
    if (pending.is_some() != (count > 0))
        || (status == session::SessionStatus::AwaitingApproval) != (count > 0)
    {
        return Err(invalid("pending_approval"));
    }
    Ok(match status {
        session::SessionStatus::Idle => SessionStatus::Idle,
        session::SessionStatus::Queued => SessionStatus::Queued,
        session::SessionStatus::Running => SessionStatus::Running,
        session::SessionStatus::AwaitingApproval => SessionStatus::AwaitingApproval(
            pending.ok_or_else(|| invalid("pending_approval"))?,
            std::num::NonZeroU32::new(count).ok_or_else(|| invalid("pending_approval_count"))?,
        ),
        session::SessionStatus::AwaitingChoice => {
            let choice = from.pending_choice;
            SessionStatus::AwaitingChoice(choice.ok_or_else(|| invalid("pending_choice"))?)
        }
        session::SessionStatus::Error(ErrorReason::Failed) => {
            SessionStatus::Error(SessionErrorReason::Failed)
        }
        session::SessionStatus::Error(ErrorReason::Interrupted) => {
            SessionStatus::Error(SessionErrorReason::Interrupted)
        }
    })
}

/// The catalog mode of a session mode.
pub(crate) const fn mode(mode: Mode) -> SessionMode {
    match mode {
        Mode::Ask => SessionMode::Ask,
        Mode::Plan => SessionMode::Plan,
        Mode::Agent => SessionMode::Agent,
    }
}

/// The session mode of a catalog mode.
pub(crate) const fn session_mode(mode: SessionMode) -> Mode {
    match mode {
        SessionMode::Ask => Mode::Ask,
        SessionMode::Plan => Mode::Plan,
        SessionMode::Agent => Mode::Agent,
    }
}

/// The catalog title of a session title.
pub(crate) fn title(title: &Title) -> Result<SessionTitle, Error> {
    SessionTitle::try_from(title.as_str()).map_err(|source| Error::catalog(source, "invalid title"))
}

/// The queue actor of a catalog actor.
pub(crate) const fn actor(actor: catalog::Actor) -> work_queue::Actor {
    match actor {
        catalog::Actor::Master => work_queue::Actor::Master,
        catalog::Actor::Device(device) => work_queue::Actor::Device(device),
    }
}

/// The catalog actor of a queue actor.
pub(crate) const fn catalog_actor(actor: work_queue::Actor) -> catalog::Actor {
    match actor {
        work_queue::Actor::Master => catalog::Actor::Master,
        work_queue::Actor::Device(device) => catalog::Actor::Device(device),
    }
}

fn invalid(field: &'static str) -> Error {
    master_runtime_err!(
        Invalid { field },
        "session summary value does not fit the index"
    )
}
