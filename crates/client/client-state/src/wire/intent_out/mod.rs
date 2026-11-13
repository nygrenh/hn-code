//! View-level intents to client DTOs.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::IdempotencyKey;
use protocol::{
    AddProfile, Archived, ClientBody, CreateSession, EnqueueTurn, GetMasterInfo, GetSession,
    ListProfiles, ListProjects, ListSessions, MessageContent, PageToken, ProfileParamsW, ReadBlob,
    ReasoningLevel, RegisterProject, RenameSession, SessionPolicySpec, Stop, TurnItem, WireBytes,
    WireDigest,
};

use crate::view::{
    Delivery, IncludeArchived, Mode, Mutation, ReadRequest, SessionPolicyChoice, StopRequest,
    TurnOverrides,
};

fn wire_mode(mode: Mode) -> protocol::Mode {
    protocol::Mode::new(mode.code())
}

const fn wire_archived(include: IncludeArchived) -> Archived {
    match include {
        IncludeArchived::No => Archived::No,
        IncludeArchived::Yes => Archived::Yes,
    }
}

fn wire_overrides(overrides: TurnOverrides) -> protocol::TurnOverrides {
    protocol::TurnOverrides {
        profile: overrides.profile,
        mode: overrides.mode.map(wire_mode),
    }
}

fn wire_policy(policy: SessionPolicyChoice) -> SessionPolicySpec {
    SessionPolicySpec {
        mode: wire_mode(policy.mode),
        default_profile: policy.default_profile,
    }
}

/// The request body of one send; every send of a change uses the same `key`.
pub(crate) fn mutation_body(mutation: &Mutation, key: IdempotencyKey) -> ClientBody {
    match mutation {
        Mutation::RegisterProject {
            name,
            repo_path,
            default_branch,
            ..
        } => ClientBody::RegisterProject(RegisterProject {
            name: name.clone(),
            repo_path: repo_path.clone(),
            default_branch: default_branch.clone(),
            idempotency_key: key,
        }),
        Mutation::CreateSession {
            project,
            title,
            policy,
        } => ClientBody::CreateSession(CreateSession {
            project_id: *project.id(),
            title: title.clone(),
            policy: policy.map(wire_policy),
            idempotency_key: key,
        }),
        Mutation::RenameSession { session, title } => ClientBody::RenameSession(RenameSession {
            session_id: *session.id(),
            title: title.clone(),
            idempotency_key: key,
        }),
        Mutation::SendTurn {
            session,
            markdown,
            overrides,
            delivery,
        } => ClientBody::EnqueueTurn(EnqueueTurn {
            session_id: *session.id(),
            idempotency_key: key,
            item: TurnItem {
                content: MessageContent::Inline {
                    markdown: markdown.clone(),
                },
                attachments: Vec::new(),
                overrides: wire_overrides(*overrides),
                delivery: match delivery {
                    Delivery::NextTurn => protocol::Delivery::NextTurn,
                    Delivery::Steer => protocol::Delivery::Steer,
                },
            },
        }),
        Mutation::Stop { session, request } => ClientBody::Stop(Stop {
            session_id: *session.id(),
            idempotency_key: key,
            scope: match request {
                StopRequest::RunningTurn => protocol::StopScope::RunningTurn,
                StopRequest::Item(item) => protocol::StopScope::Item(*item),
                StopRequest::Everything => protocol::StopScope::Everything,
            },
        }),
        Mutation::AddProfile {
            name,
            provider_kind,
            model,
            base_url,
            params,
            secret,
            ..
        } => ClientBody::AddProfile(AddProfile {
            name: name.clone(),
            provider_kind: provider_kind.clone(),
            model: model.clone(),
            base_url: base_url.clone(),
            params: ProfileParamsW {
                max_output_tokens: params.max_output_tokens,
                temperature_milli: params.temperature_milli,
                reasoning: params
                    .reasoning
                    .map(|level| ReasoningLevel::new(level.code())),
            },
            secret: secret.as_ref().map(crate::view::SecretBytes::to_wire),
            idempotency_key: key,
        }),
    }
}

/// The request body of a read.
pub(crate) fn read_body(read: ReadRequest) -> ClientBody {
    match read {
        ReadRequest::ListProjects {
            include_archived, ..
        } => ClientBody::ListProjects(ListProjects {
            include_archived: wire_archived(include_archived),
        }),
        ReadRequest::ListSessions {
            project,
            include_archived,
            after,
            limit,
            ..
        } => ClientBody::ListSessions(ListSessions {
            project_id: project,
            include_archived: wire_archived(include_archived),
            after: after.map(|cursor| PageToken::new(WireBytes::new(cursor.0))),
            limit,
        }),
        ReadRequest::GetSession(session) => ClientBody::GetSession(GetSession {
            session_id: *session.id(),
        }),
        ReadRequest::ListProfiles(_) => ClientBody::ListProfiles(ListProfiles {}),
        ReadRequest::GetMasterInfo(_) => ClientBody::GetMasterInfo(GetMasterInfo {}),
        ReadRequest::ReadBlob {
            session,
            digest,
            offset,
            len,
        } => ClientBody::ReadBlob(ReadBlob {
            session_id: *session.id(),
            digest: WireDigest::from_bytes(digest.into_bytes()),
            offset,
            len,
        }),
    }
}
