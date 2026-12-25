//! Domain views to wire summaries (S3-2 §9.3 `wire::outbound`).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use catalog::{
    CatalogChange, Device, FeedChange, Project, SessionAvailability, SessionIndexEntry,
    SessionLifecycle,
};
use id_base::DeviceId;
use protocol::{
    Archived, Availability, CatalogChangeEntry, DeviceInfo, Effects, FailureClass, IsSelf,
    ItemKind, ItemState, ItemStateW, LaneKind, LaneW, Mode, OutcomeW, ProjectInfo, Replayed,
    SessionDetail, SessionFlags, SessionPolicyW, SessionStatus, SessionSummary, TitleSource,
    TurnOverrides, UnixMillis, WireActor, WorkItemSummary,
};
use time_base::Timestamp;
use work_queue::{
    Delivery, ItemPayload, Lane, MessageContent, PlanNote, StateKind, SummaryFocus, TurnPayload,
    WorkItem,
};

pub(crate) use choice::{summary_choice_end, summary_choice_info, summary_choice_responded};
pub(crate) use detail::{approval_summary, attention_entry, session_detail, tool_effect};
pub(crate) use environment::{environment_source, project_environment};
pub(crate) use models::{model_info, model_page, model_page_token};
pub(crate) use pairing::{device_info, invite_info};
pub(crate) use payload::work_item_payload;
pub(crate) use plan::{plan_refusal, plan_responded};
pub(crate) use profile::{model_server, profile_info, profile_revision, provider_kind_info};
pub(crate) use scratch::{scratch_chunk, scratch_entry};
pub(crate) use script::{children_page, open_script, scripts_page, tool_args};
pub(crate) use usage::context_usage;

mod choice;
mod detail;
mod environment;
mod models;
mod pairing;
mod payload;
mod plan;
mod profile;
mod scratch;
mod script;
mod usage;

/// Longest `WorkItemSummary.preview`.
const MAX_ITEM_PREVIEW: usize = 512;

pub(crate) const fn millis(at: Timestamp) -> UnixMillis {
    UnixMillis(at.unix_millis())
}

pub(crate) const fn replayed(replayed: bool) -> Replayed {
    if replayed {
        Replayed::Yes
    } else {
        Replayed::No
    }
}

pub(crate) const fn actor(actor: catalog::Actor) -> WireActor {
    match actor {
        catalog::Actor::Master => WireActor::Master,
        catalog::Actor::Device(device) => WireActor::Device(device),
    }
}

pub(crate) const fn queue_actor(actor: work_queue::Actor) -> WireActor {
    match actor {
        work_queue::Actor::Master => WireActor::Master,
        work_queue::Actor::Device(device) => WireActor::Device(device),
    }
}

/// A resolved approval's state code; the wire's `pending` is never an outcome.
pub(crate) const fn approval_state(
    outcome: session_runtime::re_exports::ApprovalOutcome,
) -> protocol::ApprovalState {
    use session_runtime::re_exports::ApprovalOutcome as Outcome;
    match outcome {
        Outcome::Approved => protocol::ApprovalState::APPROVED,
        Outcome::Denied => protocol::ApprovalState::DENIED,
        Outcome::TimedOut => protocol::ApprovalState::TIMED_OUT,
        Outcome::CancelledByStop => protocol::ApprovalState::CANCELLED_BY_STOP,
        Outcome::Interrupted => protocol::ApprovalState::INTERRUPTED,
        Outcome::Unknown(code) => protocol::ApprovalState::new(code.saturating_add(1)),
    }
}

pub(crate) fn project_info(project: &Project) -> ProjectInfo {
    ProjectInfo {
        project_id: project.project_id,
        name: project.name.as_str().to_owned(),
        repo_path: project.repo_path.as_str().to_owned(),
        archived: if project.archived.is_some() {
            Archived::Yes
        } else {
            Archived::No
        },
        created_by: actor(project.created_by),
        created_at_ms: millis(project.created_at),
        revision: u32::try_from(project.revision.get()).unwrap_or(u32::MAX),
        environment: project
            .environment
            .as_ref()
            .map(environment::environment_summary),
        ext: Vec::new(),
    }
}

pub(crate) fn session_status(status: catalog::SessionStatus) -> SessionStatus {
    match status {
        catalog::SessionStatus::Idle => SessionStatus::IDLE,
        catalog::SessionStatus::Queued => SessionStatus::QUEUED,
        catalog::SessionStatus::Running => SessionStatus::RUNNING,
        catalog::SessionStatus::AwaitingApproval(..) => SessionStatus::AWAITING_APPROVAL,
        catalog::SessionStatus::AwaitingChoice(_) => SessionStatus::AWAITING_CHOICE,
        catalog::SessionStatus::Error(_) => SessionStatus::ERROR,
    }
}

pub(crate) const fn live_status(status: session::SessionStatus) -> SessionStatus {
    match status {
        session::SessionStatus::Idle => SessionStatus::IDLE,
        session::SessionStatus::Queued => SessionStatus::QUEUED,
        session::SessionStatus::Running => SessionStatus::RUNNING,
        session::SessionStatus::AwaitingApproval => SessionStatus::AWAITING_APPROVAL,
        session::SessionStatus::AwaitingChoice => SessionStatus::AWAITING_CHOICE,
        session::SessionStatus::Error(_) => SessionStatus::ERROR,
    }
}

pub(crate) fn session_flags(entry: &SessionIndexEntry) -> SessionFlags {
    let parts = entry.parts();
    SessionFlags {
        archived: match parts.lifecycle {
            SessionLifecycle::Archived(_) => Archived::Yes,
            SessionLifecycle::Creating
            | SessionLifecycle::Active
            | SessionLifecycle::Deleting(_) => Archived::No,
        },
        unavailable: match parts.availability {
            SessionAvailability::Ok => Availability::Ok,
            SessionAvailability::Unavailable(_) | SessionAvailability::Missing(_) => {
                Availability::Unavailable
            }
        },
    }
}

pub(crate) fn session_summary(entry: &SessionIndexEntry) -> SessionSummary {
    let parts = entry.parts();
    let summary = &parts.summary;
    SessionSummary {
        session_id: parts.session_id,
        project_id: parts.project_id,
        title: summary.title.as_str().to_owned(),
        title_source: match summary.title_source {
            catalog::TitleSource::None => TitleSource::NONE,
            catalog::TitleSource::Auto => TitleSource::AUTO,
            catalog::TitleSource::User => TitleSource::USER,
        },
        status: session_status(summary.status),
        flags: session_flags(entry),
        last_activity_ms: millis(summary.last_activity_at),
        head_seq: summary.indexed_through.to_u64(),
        queued: summary.queued.get(),
        pending_approvals: summary.status.pending_approvals(),
        oldest_approval: summary.status.oldest_approval(),
        created_by: actor(parts.created_by),
        created_at_ms: millis(parts.created_at),
        ext: Vec::new(),
    }
}

/// The detail fields the index row holds; [`session_detail`] adds the database's.
pub(crate) fn session_detail_base(entry: &SessionIndexEntry) -> SessionDetail {
    let summary = &entry.parts().summary;
    SessionDetail {
        session: session_summary(entry),
        head_hash: None,
        active_leaf: None,
        policy: SessionPolicyW {
            mode: match summary.mode {
                catalog::SessionMode::Ask => Mode::ASK,
                catalog::SessionMode::Plan => Mode::PLAN,
                catalog::SessionMode::Agent => Mode::AGENT,
            },
            default_profile: summary.default_profile,
            allow_rules: Vec::new(),
            approval_timeout_s: None,
            as_of_seq: summary.indexed_through.to_u64(),
        },
        context: None,
        scratch_root: None,
    }
}

pub(crate) fn catalog_change(change: &FeedChange) -> CatalogChangeEntry {
    CatalogChangeEntry {
        seq: change.seq.to_u64(),
        change: match &change.change {
            CatalogChange::ProjectUpsert(project) => {
                protocol::CatalogChange::ProjectUpsert(project_info(project))
            }
            CatalogChange::SessionUpsert(entry) => {
                protocol::CatalogChange::SessionUpsert(session_summary(entry))
            }
            CatalogChange::SessionRemoved(session) => {
                protocol::CatalogChange::SessionRemoved(*session)
            }
        },
    }
}

pub(crate) fn item_state_kind(state: StateKind) -> ItemStateW {
    ItemStateW {
        state: state_code(state),
        outcome: None,
    }
}

const fn state_code(state: StateKind) -> ItemState {
    match state {
        StateKind::Queued => ItemState::QUEUED,
        StateKind::Running => ItemState::RUNNING,
        StateKind::Stopping => ItemState::STOPPING,
        StateKind::Succeeded => ItemState::SUCCEEDED,
        StateKind::Failed => ItemState::FAILED,
        StateKind::Stopped => ItemState::STOPPED,
        StateKind::Interrupted => ItemState::INTERRUPTED,
        StateKind::Cancelled => ItemState::CANCELLED,
        StateKind::Delivered => ItemState::DELIVERED,
    }
}

pub(crate) fn item_state(state: &work_queue::ItemState) -> ItemStateW {
    use work_queue::ItemState as State;
    let outcome = match state {
        State::Failed { class, message } => Some(OutcomeW {
            class: failure_class(*class),
            by: None,
            effects: None,
            message: message
                .as_ref()
                .map(|message| truncate(message.as_str(), protocol::MAX_OUTCOME_MESSAGE))
                .unwrap_or_default(),
        }),
        State::Stopped { by } | State::Cancelled { by } => Some(OutcomeW {
            class: FailureClass::new(0),
            by: Some(queue_actor(by.actor)),
            effects: None,
            message: String::new(),
        }),
        State::Interrupted { effects, .. } => Some(OutcomeW {
            class: FailureClass::new(0),
            by: None,
            effects: Some(match effects {
                work_queue::Effects::None => Effects::NONE,
                work_queue::Effects::Possible => Effects::POSSIBLE,
            }),
            message: String::new(),
        }),
        State::Queued
        | State::Running
        | State::Stopping
        | State::Succeeded
        | State::Delivered { .. } => None,
    };
    ItemStateW {
        state: state_code(state.kind()),
        outcome,
    }
}

pub(crate) const fn failure_class(class: work_queue::FailureClass) -> FailureClass {
    use work_queue::FailureClass as Class;
    match class {
        Class::ProviderAuth => FailureClass::PROVIDER_AUTH,
        Class::ProviderBilling => FailureClass::PROVIDER_BILLING,
        Class::ProviderRateLimited => FailureClass::PROVIDER_RATE_LIMITED,
        Class::ProviderUnavailable => FailureClass::PROVIDER_UNAVAILABLE,
        Class::ProviderTimeout => FailureClass::PROVIDER_TIMEOUT,
        Class::ProviderInvalidResponse => FailureClass::PROVIDER_INVALID_RESPONSE,
        Class::ProviderInvalidRequest => FailureClass::PROVIDER_INVALID_REQUEST,
        Class::ProviderModelUnavailable => FailureClass::PROVIDER_MODEL_UNAVAILABLE,
        Class::OutputLimit => FailureClass::OUTPUT_LIMIT,
        Class::ContentFilter => FailureClass::CONTENT_FILTER,
        Class::SummaryFailed => FailureClass::SUMMARY_FAILED,
        Class::ContextTooLarge => FailureClass::CONTEXT_TOO_LARGE,
        Class::NoProfile => FailureClass::NO_PROFILE,
        Class::TurnBudgetExceeded => FailureClass::TURN_BUDGET_EXCEEDED,
        Class::WorkspaceError => FailureClass::WORKSPACE_ERROR,
        Class::WorkspaceBusy => FailureClass::WORKSPACE_BUSY,
        Class::ResourceBusy => FailureClass::RESOURCE_BUSY,
        Class::Internal => FailureClass::INTERNAL,
        Class::Rejected => FailureClass::REJECTED,
    }
}

/// One attempt; a number past `u16::MAX` saturates.
pub(crate) fn attempt(attempt: &work_queue::AttemptSummary) -> protocol::AttemptW {
    protocol::AttemptW {
        attempt: u16::try_from(attempt.number).unwrap_or(u16::MAX),
        started_at_ms: millis(attempt.started_at),
        finished_at_ms: attempt.finished_at.map(millis),
        state: match attempt.state() {
            work_queue::AttemptState::Started => protocol::AttemptState::STARTED,
            work_queue::AttemptState::Finished => protocol::AttemptState::FINISHED,
        },
    }
}

pub(crate) fn work_item(item: &WorkItem) -> WorkItemSummary {
    let overrides = item.overrides();
    let kind = item.kind();
    WorkItemSummary {
        item_id: item.id(),
        lane: lane(item.lane()),
        kind: item_kind(kind),
        position: u32::try_from(item.position().get()).unwrap_or(u32::MAX),
        state: item_state(item.state()),
        revision: item.revision().get(),
        delivery: kind.allows_steer().then_some(match item.delivery() {
            Delivery::NextTurn => protocol::Delivery::NextTurn,
            Delivery::Steer => protocol::Delivery::Steer,
        }),
        overrides: kind.allows_overrides().then_some(TurnOverrides {
            profile: overrides.profile,
            mode: overrides.mode.map(mode),
        }),
        preview: preview(item.payload()),
        turn_id: match item.state() {
            work_queue::ItemState::Delivered { turn } => Some(*turn),
            _ => None,
        },
        retry_of: item.retry_of(),
        target: match item.payload() {
            ItemPayload::Control(work_queue::ControlPayload::Stop(
                work_queue::StopScope::Item(target),
            )) => Some(*target),
            _ => None,
        },
        submitted_by: queue_actor(item.submitted().by),
        submitted_at_ms: millis(item.submitted().at),
        last_edited_by: item.edited().map(|edit| queue_actor(edit.by)),
        updated_at_ms: millis(
            item.finished_at()
                .or(item.edited().map(|edit| edit.at))
                .or(item.claimed_at())
                .unwrap_or(item.submitted().at),
        ),
        ext: Vec::new(),
    }
}

pub(crate) const fn mode(mode: work_queue::Mode) -> Mode {
    match mode {
        work_queue::Mode::Ask => Mode::ASK,
        work_queue::Mode::Plan => Mode::PLAN,
        work_queue::Mode::Agent => Mode::AGENT,
    }
}

fn lane(lane: &Lane) -> LaneW {
    let (kind, key) = match lane {
        Lane::Control => (LaneKind::CONTROL, None),
        Lane::Turn => (LaneKind::TURN, None),
        Lane::Workspace => (LaneKind::WORKSPACE, None),
        Lane::Background(key) => (LaneKind::BACKGROUND, Some(key.as_str().to_owned())),
        Lane::Subagent(key) => (LaneKind::SUBAGENT, Some(key.as_str().to_owned())),
    };
    LaneW { kind, key }
}

const fn item_kind(kind: work_queue::ItemKind) -> ItemKind {
    use work_queue::ItemKind as Kind;
    match kind {
        Kind::Turn => ItemKind::TURN,
        Kind::Regenerate => ItemKind::REGENERATE,
        Kind::EditAndResend => ItemKind::EDIT_AND_RESEND,
        Kind::SetPolicy => ItemKind::SET_POLICY,
        Kind::SetActiveBranch => ItemKind::SET_ACTIVE_BRANCH,
        Kind::Execute => ItemKind::EXECUTE,
        Kind::GenerateTitle => ItemKind::GENERATE_TITLE,
        Kind::Stop => ItemKind::STOP,
        Kind::SetTitle => ItemKind::SET_TITLE,
        Kind::CarryOutPlan => ItemKind::CARRY_OUT_PLAN,
        Kind::Summarise => ItemKind::SUMMARISE,
        Kind::SelectContextRoot => ItemKind::SELECT_CONTEXT_ROOT,
    }
}

fn preview(payload: &ItemPayload) -> String {
    let content = match payload {
        ItemPayload::Turn(
            TurnPayload::Turn(message) | TurnPayload::EditAndResend { message, .. },
        ) => message.content(),
        ItemPayload::Turn(TurnPayload::CarryOutPlan(work)) => {
            let note = work.note.as_ref().map_or("", PlanNote::as_str);
            return truncate(note, MAX_ITEM_PREVIEW);
        }
        ItemPayload::Turn(TurnPayload::Summarise { focus }) => {
            let focus = focus.as_ref().map_or("", SummaryFocus::as_str);
            return truncate(focus, MAX_ITEM_PREVIEW);
        }
        ItemPayload::Control(work_queue::ControlPayload::SetTitle(title)) => {
            return truncate(title.as_str(), MAX_ITEM_PREVIEW);
        }
        _ => return String::new(),
    };
    match content {
        MessageContent::Inline(text) => truncate(text.as_str(), MAX_ITEM_PREVIEW),
        MessageContent::Blob { preview, .. } => truncate(preview.as_str(), MAX_ITEM_PREVIEW),
    }
}

/// The longest prefix of `text` within `max` bytes, cut at a character boundary.
pub(crate) fn truncate(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or_default().to_owned()
}
