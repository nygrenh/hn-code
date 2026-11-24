//! Wire requests to domain commands (S3-2 §9.3 `wire::inbound`). Bounds are re-checked as
//! domain invariants; the acting party always comes from the connection, never the body.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::path::PathBuf;

use catalog::{
    BaseUrl, DeviceKind, DeviceName, DeviceStaticPub, InviteCode, InviteLabel, InviteTtl,
    ModelName, NewDevice, ProfileName, ProfileParams, ProjectName, ProviderKind, ReasoningEffort,
    Revision,
};
use id_base::SessionId;
use master_runtime::{
    AddProfile, CreateInvite, CreateSession, PairRequest, RegisterProject, UpdateProject,
};
use protocol::{ReasoningLevel, WireError};
use session::{ApprovalDecision, DenyReason};
use session_runtime::{
    EnqueueRequest, EventCursor, RespondApprovalRequest, StopRequest, SubscribeRequest,
};
use work_queue::{
    AllowMatcher, AllowRuleSpec, AllowRuleTool, ApplyStrategy, ApplyTarget, Argv, Attachment,
    AttachmentName, BranchName, CommitMessage, ContentPreview, Delivery, Effect, EnqueueCommand,
    ExecuteCommand, ExecuteTimeout, ItemPayload, Lane, MessageContent, Mode, RulePattern,
    StopScope, Title, TurnMessage, TurnOverrides, TurnPayload, WorkingDir, WorkspacePayload,
};

use crate::wire::errors::malformed_request;

pub(crate) use work::{edit_and_resend, generate_title, regenerate, set_active_branch, set_policy};

pub(crate) mod queue;
mod work;

fn check<T, E>(field: &'static str, value: Result<T, E>) -> Result<T, WireError> {
    value.map_err(|_rejected| malformed_request(field))
}

pub(crate) fn mode(mode: protocol::Mode) -> Result<Mode, WireError> {
    match mode {
        protocol::Mode::ASK => Ok(Mode::Ask),
        protocol::Mode::PLAN => Ok(Mode::Plan),
        protocol::Mode::AGENT => Ok(Mode::Agent),
        _ => Err(malformed_request("mode")),
    }
}

pub(crate) fn register_project(
    body: &protocol::RegisterProject,
) -> Result<RegisterProject, WireError> {
    let path = PathBuf::from(&body.repo_path);
    if !path.is_absolute() {
        return Err(malformed_request("repo_path"));
    }
    Ok(RegisterProject {
        repo_path: path,
        name: Some(check("name", ProjectName::try_from(body.name.as_str()))?),
    })
}

pub(crate) fn update_project(body: &protocol::UpdateProject) -> Result<UpdateProject, WireError> {
    Ok(UpdateProject {
        project_id: body.project_id,
        expected_revision: revision(body.expected_revision)?,
        name: body
            .name
            .as_deref()
            .map(|name| check("name", ProjectName::try_from(name)))
            .transpose()?,
        default_branch: body
            .default_branch
            .as_deref()
            .map(|branch| check("default_branch", catalog::BranchName::try_from(branch)))
            .transpose()?,
    })
}

/// A project revision precondition; zero is invalid.
pub(crate) fn revision(value: u32) -> Result<Revision, WireError> {
    check("expected_revision", Revision::try_from(u64::from(value)))
}

pub(crate) fn create_session(body: &protocol::CreateSession) -> Result<CreateSession, WireError> {
    let title = body
        .title
        .as_deref()
        .map(|title| check("title", Title::new(title)))
        .transpose()?;
    let (mode, default_profile) = match body.policy {
        Some(policy) => (mode(policy.mode)?, policy.default_profile),
        None => (Mode::Ask, None),
    };
    Ok(CreateSession {
        project_id: body.project_id,
        title,
        mode,
        default_profile,
    })
}

pub(crate) fn title(text: &str) -> Result<Title, WireError> {
    if text.is_empty() {
        return Err(malformed_request("title"));
    }
    check("title", Title::new(text))
}

pub(crate) fn add_profile(body: protocol::AddProfile) -> Result<AddProfile, WireError> {
    let secret = body
        .secret
        .map(|secret| {
            check(
                "secret",
                key_store::WriteOnlySecret::new(secret.expose().to_vec()),
            )
        })
        .transpose()?;
    Ok(AddProfile {
        name: check("name", ProfileName::try_from(body.name.as_str()))?,
        provider_kind: check(
            "provider_kind",
            ProviderKind::try_from(body.provider_kind.as_str()),
        )?,
        model: check("model", ModelName::try_from(body.model.as_str()))?,
        base_url: body
            .base_url
            .as_deref()
            .map(|url| check("base_url", BaseUrl::try_from(url)))
            .transpose()?,
        params: profile_params(body.params)?,
        secret,
    })
}

fn profile_params(params: protocol::ProfileParamsW) -> Result<ProfileParams, WireError> {
    Ok(ProfileParams {
        max_output_tokens: params
            .max_output_tokens
            .map(|tokens| check("params.max_output_tokens", tokens.try_into()))
            .transpose()?,
        context_window_tokens: None,
        temperature_milli: params
            .temperature_milli
            .map(|milli| check("params.temperature_milli", milli.try_into()))
            .transpose()?,
        reasoning_effort: params
            .reasoning
            .map(|level| match level {
                ReasoningLevel::LOW => Ok(ReasoningEffort::Low),
                ReasoningLevel::MEDIUM => Ok(ReasoningEffort::Medium),
                ReasoningLevel::HIGH => Ok(ReasoningEffort::High),
                _ => Err(malformed_request("params.reasoning")),
            })
            .transpose()?,
    })
}

pub(crate) fn provider_secret(
    secret: &protocol::WriteOnlySecret,
) -> Result<key_store::WriteOnlySecret, WireError> {
    check(
        "secret",
        key_store::WriteOnlySecret::new(secret.expose().to_vec()),
    )
}

pub(crate) fn create_invite(body: &protocol::CreateInvite) -> Result<CreateInvite, WireError> {
    let ttl = std::time::Duration::from_secs(u64::from(body.ttl_s));
    Ok(CreateInvite {
        label: check("label", InviteLabel::try_from(body.label.as_str()))?,
        ttl: check("ttl_s", InviteTtl::try_from(ttl))?,
    })
}

pub(crate) fn pair(body: &protocol::Pair, peer: DeviceStaticPub) -> Result<PairRequest, WireError> {
    let kind = match body.device_kind.get() {
        1 => DeviceKind::Cli,
        2 => DeviceKind::Gui,
        3 => DeviceKind::Mobile,
        _ => DeviceKind::Other,
    };
    Ok(PairRequest {
        invite_id: body.invite_id,
        code: InviteCode::from_bytes(*body.code.expose()),
        device: NewDevice {
            static_pub: peer,
            name: check(
                "device_name",
                DeviceName::try_from(body.device_name.as_str()),
            )?,
            kind,
        },
    })
}

pub(crate) fn enqueue_turn(
    body: &protocol::EnqueueTurn,
    by: work_queue::Actor,
) -> Result<EnqueueRequest, WireError> {
    let item = &body.item;
    let message = turn_message(&item.content, &item.attachments)?;
    let delivery = match item.delivery {
        protocol::Delivery::NextTurn => Delivery::NextTurn,
        protocol::Delivery::Steer => Delivery::Steer,
    };
    turn_request(
        TurnPayload::Turn(message),
        overrides(item.overrides)?,
        delivery,
        by,
        body.idempotency_key,
    )
}

/// A message with its attachments, re-checked as domain values.
pub(crate) fn turn_message(
    content: &protocol::MessageContent,
    attachments: &[protocol::AttachmentRefW],
) -> Result<TurnMessage, WireError> {
    let content = match content {
        protocol::MessageContent::Inline { markdown } => {
            check("content", MessageContent::inline(markdown.as_str()))?
        }
        protocol::MessageContent::Blob { blob, preview } => check(
            "content",
            MessageContent::blob(
                integrity_base::BlobDigest::from_bytes(blob.digest.into_bytes()),
                check("preview", ContentPreview::new(preview.as_str()))?,
                blob.size,
            ),
        )?,
    };
    let attachments = attachments
        .iter()
        .map(|attachment| {
            Ok(Attachment {
                digest: integrity_base::BlobDigest::from_bytes(attachment.blob.digest.into_bytes()),
                name: check("attachments", AttachmentName::new(attachment.name.as_str()))?,
            })
        })
        .collect::<Result<Vec<_>, WireError>>()?;
    check("content", TurnMessage::new(content, attachments))
}

pub(crate) fn overrides(wire: protocol::TurnOverrides) -> Result<TurnOverrides, WireError> {
    Ok(TurnOverrides {
        profile: wire.profile,
        mode: wire.mode.map(mode).transpose()?,
    })
}

/// Queues `payload` in the turn lane.
pub(crate) fn turn_request(
    payload: TurnPayload,
    overrides: TurnOverrides,
    delivery: Delivery,
    by: work_queue::Actor,
    key: id_base::IdempotencyKey,
) -> Result<EnqueueRequest, WireError> {
    let command = check(
        "item",
        EnqueueCommand::new(Lane::Turn, ItemPayload::Turn(payload), overrides, delivery),
    )?;
    Ok(EnqueueRequest {
        command,
        by,
        key,
        uploads: Vec::new(),
    })
}

/// Queues `payload` in the workspace lane.
fn workspace_request(
    payload: WorkspacePayload,
    by: work_queue::Actor,
    key: id_base::IdempotencyKey,
) -> Result<EnqueueRequest, WireError> {
    let command = check(
        "item",
        EnqueueCommand::new(
            Lane::Workspace,
            ItemPayload::Workspace(payload),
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

pub(crate) fn enqueue_execute(
    body: &protocol::EnqueueExecute,
    by: work_queue::Actor,
) -> Result<EnqueueRequest, WireError> {
    let item = &body.item;
    let command = ExecuteCommand {
        argv: check("argv", Argv::new(item.argv.clone()))?,
        cwd: check("cwd", WorkingDir::new(item.cwd.as_str()))?,
        timeout: check(
            "timeout_s",
            ExecuteTimeout::from_millis(item.timeout_s.saturating_mul(1_000)),
        )?,
    };
    workspace_request(WorkspacePayload::Execute(command), by, body.idempotency_key)
}

pub(crate) fn enqueue_commit(
    body: &protocol::EnqueueCommit,
    by: work_queue::Actor,
) -> Result<EnqueueRequest, WireError> {
    let message = check("message", CommitMessage::new(body.item.message.as_str()))?;
    workspace_request(
        WorkspacePayload::Commit { message },
        by,
        body.idempotency_key,
    )
}

pub(crate) fn enqueue_apply(
    body: &protocol::EnqueueApply,
    by: work_queue::Actor,
) -> Result<EnqueueRequest, WireError> {
    let target = match &body.item.target {
        protocol::ApplyTarget::DefaultBranch => ApplyTarget::DefaultBranch,
        protocol::ApplyTarget::Branch(branch) => {
            ApplyTarget::Branch(check("target", BranchName::new(branch.as_str()))?)
        }
    };
    workspace_request(
        WorkspacePayload::Apply {
            target,
            strategy: ApplyStrategy::FastForward,
        },
        by,
        body.idempotency_key,
    )
}

/// An approval answer; the acting party comes from the connection.
pub(crate) fn respond_approval(
    body: &protocol::RespondApproval,
    by: work_queue::Actor,
) -> Result<RespondApprovalRequest, WireError> {
    let decision = match &body.decision {
        protocol::Decision::Approve => ApprovalDecision::Approve {
            remember: body
                .remember
                .as_ref()
                .map(|spec| allow_rule(spec, "remember"))
                .transpose()?,
        },
        protocol::Decision::Deny { reason } => {
            if body.remember.is_some() {
                return Err(malformed_request("remember"));
            }
            ApprovalDecision::Deny {
                // The wire allows longer reasons than the record keeps.
                reason: (!reason.is_empty()).then(|| DenyReason::truncated(reason)),
            }
        }
    };
    Ok(RespondApprovalRequest {
        approval: body.approval_id,
        decision,
        by,
        key: body.idempotency_key,
    })
}

/// An allow-rule spec; `field` names it in errors.
pub(crate) fn allow_rule(
    spec: &protocol::AllowRuleSpecW,
    field: &str,
) -> Result<AllowRuleSpec, WireError> {
    let invalid = |part: &str| malformed_request(&format!("{field}.{part}"));
    let effect = match spec.effect {
        protocol::ToolEffect::READ_WORKSPACE => Effect::ReadWorkspace,
        protocol::ToolEffect::WRITE_WORKSPACE => Effect::WriteWorkspace,
        protocol::ToolEffect::RUN_PROCESS => Effect::RunProcess,
        protocol::ToolEffect::NETWORK => Effect::Network,
        protocol::ToolEffect::EXTERNAL => Effect::External,
        _ => return Err(invalid("effect")),
    };
    let matcher = match protocol::RuleMatcher::from_open(&spec.matcher) {
        Ok(Some(protocol::RuleMatcher::Any)) => AllowMatcher::Any,
        Ok(Some(protocol::RuleMatcher::ArgvPrefix(argv))) => {
            // The domain pattern is whitespace-separated words.
            if argv.is_empty()
                || argv
                    .iter()
                    .any(|word| word.is_empty() || word.contains(char::is_whitespace))
            {
                return Err(invalid("matcher"));
            }
            AllowMatcher::ArgvPrefix(
                RulePattern::new(argv.join(" ").as_str())
                    .map_err(|_rejected| invalid("matcher"))?,
            )
        }
        Ok(Some(protocol::RuleMatcher::PathGlob(glob))) => AllowMatcher::PathGlob(
            RulePattern::new(glob.as_str()).map_err(|_rejected| invalid("matcher"))?,
        ),
        Ok(None) | Err(_) => return Err(invalid("matcher")),
    };
    Ok(AllowRuleSpec {
        tool: AllowRuleTool::new(spec.tool.as_str()).map_err(|_rejected| invalid("tool"))?,
        effect,
        matcher,
    })
}

pub(crate) fn stop(body: &protocol::Stop, by: work_queue::Actor) -> StopRequest {
    StopRequest {
        scope: match body.scope {
            protocol::StopScope::RunningTurn => StopScope::RunningTurn,
            protocol::StopScope::Item(item) => StopScope::Item(item),
            protocol::StopScope::Everything => StopScope::Everything,
        },
        by,
        key: body.idempotency_key,
    }
}

pub(crate) fn subscribe_session(
    body: &protocol::SubscribeSession,
) -> (SessionId, SubscribeRequest) {
    let request = SubscribeRequest {
        from: EventCursor {
            after_seq: body.from.after_seq,
            after_hash: body
                .from
                .after_hash
                .map(|hash| integrity_base::EventHash::from_bytes(hash.into_bytes())),
        },
        deltas: match body.deltas {
            protocol::DeltaMode::Off => session_runtime::DeltaMode::Off,
            protocol::DeltaMode::On | protocol::DeltaMode::OnWithToolArgs => {
                session_runtime::DeltaMode::On
            }
        },
    };
    (body.session_id, request)
}
