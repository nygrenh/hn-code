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
};
use id_base::SessionId;
use master_runtime::{AddProfile, CreateInvite, CreateSession, PairRequest, RegisterProject};
use protocol::{ErrorDetail, InvalidRequestReason, ReasoningLevel, WireError};
use session_runtime::{EnqueueRequest, EventCursor, StopRequest, SubscribeRequest};
use work_queue::{
    Attachment, AttachmentName, ContentPreview, Delivery, EnqueueCommand, ItemPayload, Lane,
    MessageContent, Mode, StopScope, Title, TurnMessage, TurnOverrides, TurnPayload,
};

use crate::wire::errors::local;

/// A rejected request field.
pub(crate) fn invalid(field: &str) -> WireError {
    local(
        &ErrorDetail::InvalidRequest {
            field: field.to_owned(),
            reason: InvalidRequestReason::MALFORMED,
        },
        "invalid request",
        None,
    )
}

fn check<T, E>(field: &'static str, value: Result<T, E>) -> Result<T, WireError> {
    value.map_err(|_rejected| invalid(field))
}

pub(crate) fn mode(mode: protocol::Mode) -> Result<Mode, WireError> {
    match mode {
        protocol::Mode::ASK => Ok(Mode::Ask),
        protocol::Mode::PLAN => Ok(Mode::Plan),
        protocol::Mode::AGENT => Ok(Mode::Agent),
        _ => Err(invalid("mode")),
    }
}

pub(crate) fn register_project(
    body: &protocol::RegisterProject,
) -> Result<RegisterProject, WireError> {
    let path = PathBuf::from(&body.repo_path);
    if !path.is_absolute() {
        return Err(invalid("repo_path"));
    }
    Ok(RegisterProject {
        repo_path: path,
        name: Some(check("name", ProjectName::try_from(body.name.as_str()))?),
    })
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
        return Err(invalid("title"));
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
                _ => Err(invalid("params.reasoning")),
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
    let content = match &item.content {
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
    let attachments = item
        .attachments
        .iter()
        .map(|attachment| {
            Ok(Attachment {
                digest: integrity_base::BlobDigest::from_bytes(attachment.blob.digest.into_bytes()),
                name: check("attachments", AttachmentName::new(attachment.name.as_str()))?,
            })
        })
        .collect::<Result<Vec<_>, WireError>>()?;
    let message = check("content", TurnMessage::new(content, attachments))?;
    let overrides = TurnOverrides {
        profile: item.overrides.profile,
        mode: item.overrides.mode.map(mode).transpose()?,
    };
    let delivery = match item.delivery {
        protocol::Delivery::NextTurn => Delivery::NextTurn,
        protocol::Delivery::Steer => Delivery::Steer,
    };
    let command = check(
        "item",
        EnqueueCommand::new(
            Lane::Turn,
            ItemPayload::Turn(TurnPayload::Turn(message)),
            overrides,
            delivery,
        ),
    )?;
    Ok(EnqueueRequest {
        command,
        by,
        key: body.idempotency_key,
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
