//! Server DTOs to view types.
use crate::prelude::*;

use event_records::re_exports::BlobDigest;
use id_base::MasterId;
use protocol::{
    AllowRuleW, ApprovalSummaryW, Archived, Availability, BlobChunk, BlobRefW, DeviceInfo,
    DiffSummaryW, End, ErrorDetail, InviteCreated, InviteInfoW, IsSelf, MAX_APPROVAL_TIMEOUT_S,
    MIN_APPROVAL_TIMEOUT_S, MasterInfo, PreconditionCurrent, ProjectInfo, ServerBody,
    SessionDetail, SessionSummary, StopAccepted, WireActor, WireError, WorkItemDetail,
    WorkItemPayload, WorkItemSummary,
};

use crate::error::timestamp;
use crate::view::{
    Actor, ApprovalOutcome, ApprovalRespondedView, ApprovalState, ApprovalSummaryView,
    AttemptState, AttemptView, BlobChunkView, BlobRefView, ContentView, CreatedInvite, Delivery,
    DeviceInfoView, DeviceKind, DiffFileView, DiffSummaryView, Effects, FailureClass, FileChange,
    IntentReply, InviteInfoView, InviteLink, ItemKind, ItemState, LaneKind, MasterInfoView, Mode,
    NotFoundEntity, PageCursor, PairingSecret, Permission, PlanOutcome, PlanRefusal,
    PreconditionView, ProjectView, ProviderKind, Replayed, RpcCode, RpcFailure, RpcFailureDetail,
    RuleMatcher, SessionDefaults, SessionDetailView, SessionRow, SessionRuleView, SessionStatus,
    StopAcceptedView, StopTargetView, TitleSource, ToolEffect, ToolView, TurnOverrides,
    WorkItemDetailView, WorkItemView,
};
use provider::{local_models, model_page, model_server, profile_view};

mod provider;

pub(crate) const fn actor(actor: WireActor) -> Actor {
    match actor {
        WireActor::Device(device) => Actor::Device(device),
        WireActor::Master => Actor::Master,
    }
}

const fn replayed(replayed: protocol::Replayed) -> Replayed {
    match replayed {
        protocol::Replayed::No => Replayed::No,
        protocol::Replayed::Yes => Replayed::Yes,
    }
}

pub(crate) fn project_view(master: MasterId, project: ProjectInfo) -> Result<ProjectView, Error> {
    Ok(ProjectView {
        id: Q::new(master, project.project_id),
        name: project.name,
        repo_path: project.repo_path,
        archived: project.archived == Archived::Yes,
        created_by: actor(project.created_by),
        created_at: timestamp("project.created_at_ms", project.created_at_ms)?,
        revision: project.revision,
        environment: project.environment.map(super::environment::summary),
    })
}

pub(crate) fn session_row(master: MasterId, session: SessionSummary) -> Result<SessionRow, Error> {
    Ok(SessionRow {
        id: Q::new(master, session.session_id),
        project: session.project_id,
        title: session.title,
        title_source: TitleSource::from_code(session.title_source.get()),
        status: SessionStatus::from_code(session.status.get()),
        archived: session.flags.archived == Archived::Yes,
        unavailable: session.flags.unavailable == Availability::Unavailable,
        last_activity: timestamp("session.last_activity_ms", session.last_activity_ms)?,
        head_seq: session.head_seq,
        queued: session.queued,
        pending_approvals: session.pending_approvals,
        oldest_approval: session.oldest_approval,
        created_by: actor(session.created_by),
        created_at: timestamp("session.created_at_ms", session.created_at_ms)?,
    })
}

pub(crate) fn work_item(master: MasterId, item: WorkItemSummary) -> Result<WorkItemView, Error> {
    let outcome = item.state.outcome;
    Ok(WorkItemView {
        id: Q::new(master, item.item_id),
        lane: LaneKind::from_code(item.lane.kind.get()),
        lane_key: item.lane.key,
        kind: ItemKind::from_code(item.kind.get()),
        position: item.position,
        state: ItemState::from_code(item.state.state.get()),
        failure_class: outcome
            .as_ref()
            .map(|outcome| FailureClass::from_code(outcome.class.get())),
        effects: outcome
            .as_ref()
            .and_then(|outcome| outcome.effects)
            .map(|effects| Effects::from_code(effects.get())),
        ended_by: outcome.as_ref().and_then(|outcome| outcome.by).map(actor),
        outcome_message: outcome.map(|outcome| outcome.message),
        revision: item.revision,
        delivery: item.delivery.map(|delivery| match delivery {
            protocol::Delivery::NextTurn => Delivery::NextTurn,
            protocol::Delivery::Steer => Delivery::Steer,
        }),
        overrides: item.overrides.map(|overrides| TurnOverrides {
            profile: overrides.profile,
            mode: overrides.mode.map(|mode| Mode::from_code(mode.get())),
        }),
        preview: item.preview,
        turn: item.turn_id,
        retry_of: item.retry_of,
        submitted_by: actor(item.submitted_by),
        submitted_at: timestamp("item.submitted_at_ms", item.submitted_at_ms)?,
        last_edited_by: item.last_edited_by.map(actor),
        updated_at: timestamp("item.updated_at_ms", item.updated_at_ms)?,
    })
}

/// The item with its whole message; a payload of another kind is malformed.
fn work_item_detail(master: MasterId, detail: WorkItemDetail) -> Result<WorkItemDetailView, Error> {
    let malformed = || {
        client_state_err!(
            Invalid { field: "payload" },
            "work item payload is malformed"
        )
    };
    let payload = WorkItemPayload::from_open(&detail.payload)
        .map_err(|_error| malformed())?
        .filter(|payload| payload.kind() == detail.item.kind)
        .ok_or_else(malformed)?;
    let message = match payload {
        WorkItemPayload::Turn(item) => Some(item.content),
        WorkItemPayload::EditAndResend(item) => Some(item.content),
        _ => None,
    };
    let attempts = detail
        .attempts
        .into_iter()
        .map(|attempt| {
            Ok(AttemptView {
                attempt: attempt.attempt,
                started_at: timestamp("attempts.started_at_ms", attempt.started_at_ms)?,
                finished_at: attempt
                    .finished_at_ms
                    .map(|ms| timestamp("attempts.finished_at_ms", ms))
                    .transpose()?,
                state: AttemptState::from_code(attempt.state.get()),
            })
        })
        .collect::<Result<_, Error>>()?;
    Ok(WorkItemDetailView {
        item: work_item(master, detail.item)?,
        message: message.map(content_view),
        attempts,
        linked: detail.linked,
    })
}

fn content_view(content: protocol::MessageContent) -> ContentView {
    match content {
        protocol::MessageContent::Inline { markdown } => ContentView::Inline(markdown),
        protocol::MessageContent::Blob { blob, preview } => ContentView::Blob {
            blob: blob_ref(blob),
            preview,
        },
    }
}

fn stop_view(stop: StopAccepted) -> StopAcceptedView {
    StopAcceptedView {
        stop_item: stop.stop_item_id,
        targets: stop
            .targets
            .into_iter()
            .map(|target| StopTargetView {
                item: target.item_id,
                state: ItemState::from_code(target.state.state.get()),
            })
            .collect(),
    }
}

fn master_info(info: MasterInfo) -> MasterInfoView {
    MasterInfoView {
        id: info.master_id,
        name: info.name,
        provider_kinds: info
            .provider_kinds
            .into_iter()
            .map(|provider| (ProviderKind::from_code(provider.kind.get()), provider.label))
            .collect(),
        modes: info
            .modes
            .into_iter()
            .map(|mode| Mode::from_code(mode.get()))
            .collect(),
        tools: info
            .tools
            .into_iter()
            .map(|tool| ToolView {
                name: tool.name,
                effects: tool
                    .effects
                    .into_iter()
                    .map(|effect| ToolEffect::from_code(effect.get()))
                    .collect(),
                description: tool.description,
            })
            .collect(),
    }
}

fn session_detail(master: MasterId, detail: SessionDetail) -> Result<SessionDetailView, Error> {
    let approval_timeout = detail
        .policy
        .approval_timeout_s
        .map(|seconds| {
            if !(MIN_APPROVAL_TIMEOUT_S..=MAX_APPROVAL_TIMEOUT_S).contains(&seconds) {
                return Err(client_state_err!(
                    Invalid {
                        field: "approval_timeout_s"
                    },
                    "session approval timeout is out of range"
                ));
            }
            Ok(std::time::Duration::from_secs(u64::from(seconds)))
        })
        .transpose()?;
    Ok(SessionDetailView {
        row: session_row(master, detail.session)?,
        mode: Mode::from_code(detail.policy.mode.get()),
        default_profile: detail.policy.default_profile,
        active_leaf: detail.active_leaf,
        approval_timeout,
        context: detail.context.map(super::usage::context_usage),
        scratch_root: detail.scratch_root.map(Into::into),
        allow_rules: detail.policy.allow_rules.iter().map(session_rule).collect(),
    })
}

/// A known matcher that fails to decode is shown like an unknown one.
fn session_rule(rule: &AllowRuleW) -> SessionRuleView {
    let matcher = match protocol::RuleMatcher::from_open(&rule.matcher) {
        Ok(Some(protocol::RuleMatcher::Any)) => Some(RuleMatcher::Any),
        Ok(Some(protocol::RuleMatcher::ArgvPrefix(argv))) => Some(RuleMatcher::ArgvPrefix(argv)),
        Ok(Some(protocol::RuleMatcher::PathGlob(glob))) => Some(RuleMatcher::PathGlob(glob)),
        Ok(None) | Err(_) => None,
    };
    SessionRuleView {
        id: rule.rule_id,
        tool: rule.tool.clone(),
        effect: ToolEffect::from_code(rule.effect.get()),
        matcher,
        environment: rule.environment.map(super::environment::identity),
    }
}

const fn args_of(of: protocol::ToolArgsOf) -> crate::view::ToolArgsOf {
    match of {
        protocol::ToolArgsOf::Approval(id) => crate::view::ToolArgsOf::Approval(id),
        protocol::ToolArgsOf::Call(id) => crate::view::ToolArgsOf::Call(id),
    }
}

fn blob_chunk(chunk: BlobChunk) -> BlobChunkView {
    BlobChunkView {
        digest: BlobDigest::from_bytes(chunk.digest.into_bytes()),
        offset: chunk.offset,
        total_size: chunk.total_size,
        data: chunk.data.into_vec(),
        last: chunk.end == End::Eof,
    }
}

/// The view of a success reply whose kind already matched the request.
pub(crate) fn reply(master: MasterId, body: ServerBody) -> Result<IntentReply, Error> {
    Ok(match body {
        ServerBody::ProjectUpdated(body) => {
            IntentReply::Project(project_view(master, body.project)?, replayed(body.replayed))
        }
        ServerBody::SessionUpdated(body) => {
            IntentReply::Session(session_row(master, body.session)?, replayed(body.replayed))
        }
        ServerBody::ProfileUpdated(body) => {
            IntentReply::Profile(profile_view(master, body.profile)?, replayed(body.replayed))
        }
        ServerBody::Enqueued(body) => IntentReply::Enqueued(
            Box::new(work_item(master, body.item)?),
            replayed(body.replayed),
        ),
        ServerBody::QueueItemEdited(body) => IntentReply::QueueItemEdited(
            Box::new(work_item(master, body.item)?),
            replayed(body.replayed),
        ),
        ServerBody::SessionDeleted(body) => {
            IntentReply::SessionDeleted(Q::new(master, body.session_id), replayed(body.replayed))
        }
        ServerBody::QueuePage(body) => IntentReply::Queue {
            items: body
                .items
                .into_iter()
                .map(|item| work_item(master, item))
                .collect::<Result<_, _>>()?,
            change_seq: body.queue_change_seq,
            complete: body.page == protocol::Page::Last,
        },
        ServerBody::StopAccepted(body) => {
            let replay = replayed(body.replayed);
            IntentReply::StopAccepted(stop_view(body), replay)
        }
        ServerBody::ProjectList(body) => IntentReply::Projects(
            body.projects
                .into_iter()
                .map(|project| project_view(master, project))
                .collect::<Result<_, _>>()?,
        ),
        ServerBody::SessionPage(body) => IntentReply::Sessions {
            rows: body
                .sessions
                .into_iter()
                .map(|session| session_row(master, session))
                .collect::<Result<_, _>>()?,
            next: body
                .next
                .map(|token| PageCursor(token.as_bytes().to_owned())),
        },
        ServerBody::SessionDetail(body) => {
            IntentReply::SessionDetail(Box::new(session_detail(master, body)?))
        }
        ServerBody::ProfileList(body) => IntentReply::Profiles {
            profiles: body
                .profiles
                .into_iter()
                .map(|profile| profile_view(master, profile))
                .collect::<Result<_, _>>()?,
            title_profile: body.title_profile,
            servers: body.servers.into_iter().map(model_server).collect(),
        },
        ServerBody::ModelServerInfo(body) => IntentReply::ModelServer(model_server(body.server)),
        ServerBody::SessionDefaultsInfo(body) => IntentReply::SessionDefaults(SessionDefaults {
            mode: Mode::from_code(body.defaults.mode.get()),
            default_profile: body.defaults.default_profile,
            edit: Permission::from_code(body.defaults.edit.get()),
            run_commands: Permission::from_code(body.defaults.run_commands.get()),
        }),
        ServerBody::ProjectEnvironmentInfo(body) => {
            IntentReply::ProjectEnvironment(Box::new(super::environment::info(master, body)?))
        }
        ServerBody::EnvironmentSource(body) => {
            IntentReply::EnvironmentSource(Box::new(super::environment::source_view(master, body)))
        }
        ServerBody::MasterInfo(body) => IntentReply::MasterInfo(Box::new(master_info(body))),
        ServerBody::ModelPage(body) => IntentReply::Models(Box::new(model_page(body)?)),
        ServerBody::LocalModels(body) => IntentReply::LocalModels(Box::new(local_models(body))),
        ServerBody::ProbedLocalModels(body) => {
            IntentReply::ProbedLocalModels(Box::new(crate::view::ProbedLocalModelsView {
                status: crate::view::LocalModelListStatus::from_code(body.status.get()),
                models: body
                    .models
                    .into_iter()
                    .map(|model| crate::view::LocalModelView {
                        id: model.id,
                        context_window_tokens: model.context_window_tokens,
                    })
                    .collect(),
            }))
        }
        ServerBody::ChildrenPage(body) => IntentReply::Children(super::script::children(body)?),
        ServerBody::ScriptsPage(body) => IntentReply::Scripts(super::script::scripts(body)?),
        ServerBody::ToolArgs(body) => IntentReply::ToolArgs(crate::view::ToolArgsView {
            of: args_of(body.of),
            digest: BlobDigest::from_bytes(body.digest.into_bytes()),
            offset: body.offset,
            total_size: body.total_size,
            data: body.data.into_vec(),
        }),
        ServerBody::BlobChunk(body) => IntentReply::BlobChunk(blob_chunk(body)),
        ServerBody::ScratchPage(body) => IntentReply::ScratchPage(super::scratch::page(body)?),
        ServerBody::ScratchChunk(body) => IntentReply::ScratchChunk(super::scratch::chunk(body)),
        ServerBody::ApprovalResponded(body) => IntentReply::ApprovalResponded(
            ApprovalRespondedView {
                approval: body.approval_id,
                outcome: ApprovalOutcome::from_code(body.outcome.get()),
                by: actor(body.by),
                resolved_seq: body.resolved_seq,
            },
            replayed(body.replayed),
        ),
        ServerBody::PlanResponded(body) => {
            IntentReply::PlanResponded(super::plan::plan_responded(&body), replayed(body.replayed))
        }
        ServerBody::SummaryChoiceResponded(body) => IntentReply::ChoiceResponded(
            super::choice::choice_responded(&body),
            replayed(body.replayed),
        ),
        ServerBody::SummaryChoiceInfo(body) => {
            IntentReply::SummaryChoice(Box::new(super::choice::summary_choice(body)))
        }
        ServerBody::DeviceList(body) => IntentReply::Devices(
            body.devices
                .into_iter()
                .map(device_info)
                .collect::<Result<_, _>>()?,
        ),
        ServerBody::DeviceUpdated(body) => {
            IntentReply::Device(Box::new(device_info(body.device)?), replayed(body.replayed))
        }
        ServerBody::InviteList(body) => IntentReply::Invites(
            body.invites
                .into_iter()
                .map(invite_info)
                .collect::<Result<_, _>>()?,
        ),
        ServerBody::InviteCreated(body) => {
            IntentReply::InviteCreated(Box::new(created_invite(body)?))
        }
        ServerBody::InviteRevoked(body) => {
            IntentReply::InviteRevoked(body.invite_id, replayed(body.replayed))
        }
        ServerBody::WorkItemDetail(body) => {
            IntentReply::WorkItem(Box::new(work_item_detail(master, body)?))
        }
        ServerBody::ApprovalList(body) => IntentReply::Approvals {
            next: body.next,
            approvals: body
                .approvals
                .into_iter()
                .map(|approval| approval_summary(master, approval))
                .collect::<Result<_, _>>()?,
        },
        _ => IntentReply::Done,
    })
}

fn device_info(device: DeviceInfo) -> Result<DeviceInfoView, Error> {
    Ok(DeviceInfoView {
        id: device.device_id,
        name: device.name,
        kind: DeviceKind::from_code(device.kind.get()),
        paired_at: timestamp("device.paired_at_ms", device.paired_at_ms)?,
        paired_via: device.paired_via,
        last_seen: timestamp("device.last_seen_ms", device.last_seen_ms)?,
        revoked_at: device
            .revoked_at_ms
            .map(|at| timestamp("device.revoked_at_ms", at))
            .transpose()?,
        revoked_by: device.revoked_by.map(actor),
        this_device: device.this_connection == IsSelf::Yes,
    })
}

fn invite_info(invite: InviteInfoW) -> Result<InviteInfoView, Error> {
    Ok(InviteInfoView {
        id: invite.invite_id,
        label: invite.label,
        created_by: actor(invite.created_by),
        expires_at: timestamp("invite.expires_at_ms", invite.expires_at_ms)?,
        used_at: invite
            .used_at_ms
            .map(|at| timestamp("invite.used_at_ms", at))
            .transpose()?,
        used_by: invite.used_by,
        attempts_left: invite.attempts_left,
    })
}

fn created_invite(invite: InviteCreated) -> Result<CreatedInvite, Error> {
    Ok(CreatedInvite {
        id: invite.invite_id,
        code: PairingSecret::from_bytes(*invite.code.expose()),
        master: invite.master_id,
        master_key: *invite.master_static_pub.as_bytes(),
        endpoints: invite.endpoints,
        expires_at: timestamp("invite.expires_at_ms", invite.expires_at_ms)?,
        link: InviteLink::new(invite.uri.as_str().to_owned()),
    })
}

fn approval_summary(
    master: MasterId,
    approval: ApprovalSummaryW,
) -> Result<ApprovalSummaryView, Error> {
    Ok(ApprovalSummaryView {
        session: Q::new(master, approval.session_id),
        approval: approval.approval_id,
        turn: approval.turn_id,
        call: approval.tool_call_id,
        tool: approval.tool,
        effects: approval
            .effects
            .into_iter()
            .map(|effect| ToolEffect::from_code(effect.get()))
            .collect(),
        args_preview: approval.args_preview,
        args: approval.args.map(blob_ref),
        args_digest: BlobDigest::from_bytes(approval.args_digest.into_bytes()),
        args_size: approval.args_size,
        environment: approval.environment.map(super::environment::identity),
        remember_scopes: approval
            .remember_scopes
            .into_iter()
            .filter_map(super::intent_in::rule)
            .collect(),
        requested_seq: approval.requested_seq,
        requested_at: timestamp("approval.requested_at_ms", approval.requested_at_ms)?,
        state: ApprovalState::from_code(approval.state.get()),
        by: approval.by.map(actor),
        proposed_diff: approval.proposed_diff.map(diff_summary),
    })
}

fn diff_summary(diff: DiffSummaryW) -> DiffSummaryView {
    DiffSummaryView {
        blob: blob_ref(diff.blob),
        files: diff
            .files
            .into_iter()
            .map(|file| DiffFileView {
                path: file.path,
                change: FileChange::from_code(file.change.get()),
                insertions: file.insertions,
                deletions: file.deletions,
            })
            .collect(),
        files_total: diff.files_total,
        insertions: diff.insertions,
        deletions: diff.deletions,
    }
}

pub(crate) fn blob_ref(blob: BlobRefW) -> BlobRefView {
    BlobRefView {
        digest: BlobDigest::from_bytes(blob.digest.into_bytes()),
        size: blob.size,
        media_type: blob.media_type,
    }
}

fn precondition(current: PreconditionCurrent) -> PreconditionView {
    match current {
        PreconditionCurrent::Revision(revision) => PreconditionView::Revision(revision),
        PreconditionCurrent::SessionBusy(status) => {
            PreconditionView::SessionBusy(SessionStatus::from_code(status.get()))
        }
        PreconditionCurrent::Archived => PreconditionView::Archived,
        PreconditionCurrent::ProjectArchived => PreconditionView::ProjectArchived,
        PreconditionCurrent::AlreadyRegistered(project) => {
            PreconditionView::AlreadyRegistered(project)
        }
        PreconditionCurrent::NameTaken => PreconditionView::NameTaken,
        PreconditionCurrent::InUse(count) => PreconditionView::InUse(count),
        PreconditionCurrent::ApprovalResolved { outcome, by } => {
            PreconditionView::ApprovalResolved {
                state: ApprovalState::from_code(outcome.get()),
                by: by.map(actor),
            }
        }
        PreconditionCurrent::PlanDecided { outcome, by } => {
            PreconditionView::PlanRefused(PlanRefusal::Decided {
                outcome: PlanOutcome::from_code(outcome.get()),
                by: by.map(actor),
            })
        }
        PreconditionCurrent::PlanSuperseded => {
            PreconditionView::PlanRefused(PlanRefusal::Superseded)
        }
        PreconditionCurrent::LeafMoved => PreconditionView::PlanRefused(PlanRefusal::LeafMoved),
        PreconditionCurrent::TurnRunning => PreconditionView::PlanRefused(PlanRefusal::TurnRunning),
        PreconditionCurrent::LaneNotEmpty => {
            PreconditionView::PlanRefused(PlanRefusal::LaneNotEmpty)
        }
        PreconditionCurrent::ItemState(state) => {
            PreconditionView::ItemState(ItemState::from_code(state.state.get()))
        }
        PreconditionCurrent::UploadOffset(received) => PreconditionView::UploadOffset(received),
        PreconditionCurrent::Incomplete => PreconditionView::UploadIncomplete,
        PreconditionCurrent::LaneMismatch => PreconditionView::LaneMismatch,
        PreconditionCurrent::ActiveSessions(count) => PreconditionView::ActiveSessions(count),
        PreconditionCurrent::LastDevice => PreconditionView::LastDevice,
        PreconditionCurrent::InviteConsumed => PreconditionView::InviteConsumed,
        PreconditionCurrent::CaptureRunning => PreconditionView::CaptureRunning,
        PreconditionCurrent::Environment(problem) => {
            PreconditionView::Environment(crate::view::EnvironmentProblem::from_code(problem.get()))
        }
        PreconditionCurrent::SummaryChoiceAnswered { writer, by } => {
            PreconditionView::ChoiceClosed(super::choice::answered(writer, by))
        }
        PreconditionCurrent::SummaryChoiceWithdrawn(reason) => {
            PreconditionView::ChoiceClosed(super::choice::withdrawn(reason))
        }
        // `failure_detail` tells this one as a problem of the path.
        PreconditionCurrent::FileChanged => PreconditionView::Other,
    }
}

/// The view of an RPC error. A malformed detail keeps code and message.
pub(crate) fn rpc_failure(error: &WireError) -> RpcFailure {
    let detail = error.detail().ok().flatten();
    RpcFailure {
        code: RpcCode::from_code(error.code.get()),
        message: error.message.clone(),
        retry_after_ms: error.retry_after_ms,
        detail: detail.map_or(RpcFailureDetail::None, failure_detail),
    }
}

fn failure_detail(detail: ErrorDetail) -> RpcFailureDetail {
    if let Some(problem) = super::scratch::problem(&detail) {
        return RpcFailureDetail::Scratch(problem);
    }
    match detail {
        ErrorDetail::InvalidRequest { field, reason } => {
            match crate::view::FolderProblem::from_reason(reason).filter(|_| field == "repo_path") {
                Some(problem) => RpcFailureDetail::Folder(problem),
                None => RpcFailureDetail::Field(field),
            }
        }
        ErrorDetail::NotFound { entity } => {
            RpcFailureDetail::NotFound(NotFoundEntity::from_code(entity.get()))
        }
        ErrorDetail::PreconditionFailed { current } => {
            match PreconditionCurrent::from_open(&current) {
                Ok(Some(current)) => RpcFailureDetail::Precondition(precondition(current)),
                _ => RpcFailureDetail::Precondition(PreconditionView::Other),
            }
        }
        _ => RpcFailureDetail::None,
    }
}
