//! View-level intents to client DTOs.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::IdempotencyKey;
use protocol::{
    AddProfile, AllowRuleSpecW, ApplyItem, Archived, ClientBody, CommitItem, CreateSession,
    Decision, EnqueueApply, EnqueueCommit, EnqueueExecute, EnqueueTurn, ExecuteItem, GetMasterInfo,
    GetSession, ListApprovals, ListProfiles, ListProjects, ListSessions, MessageContent, PageToken,
    ProfileParamsW, ReadBlob, ReasoningLevel, RegisterProject, RenameSession, RespondApproval,
    SessionPolicySpec, Stop, TurnItem, WireBytes, WireDigest,
};

use crate::view::{
    AllowRule, ApplyTarget, ApprovalDecision, ApprovalFilter, Delivery, IncludeArchived,
    IntentFailure, Mode, Mutation, ReadRequest, RuleMatcher, SessionPolicyChoice, StopRequest,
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

fn wire_rule(rule: &AllowRule) -> Result<AllowRuleSpecW, IntentFailure> {
    let matcher = match &rule.matcher {
        RuleMatcher::Any => protocol::RuleMatcher::Any,
        RuleMatcher::ArgvPrefix(argv) => protocol::RuleMatcher::ArgvPrefix(argv.clone()),
        RuleMatcher::PathGlob(glob) => protocol::RuleMatcher::PathGlob(glob.clone()),
    };
    let matcher = matcher
        .to_open()
        .map_err(|_error| IntentFailure::InvalidRequest {
            field: String::from("remember"),
        })?;
    Ok(AllowRuleSpecW {
        tool: rule.tool.clone(),
        effect: protocol::ToolEffect::new(rule.effect.code()),
        matcher,
    })
}

/// The request body of one send; every send of a change uses the same `key`.
///
/// Fails only for a value the wire cannot carry; nothing is sent then.
pub(crate) fn mutation_body(
    mutation: &Mutation,
    key: IdempotencyKey,
) -> Result<ClientBody, IntentFailure> {
    Ok(match mutation {
        Mutation::RespondApproval {
            session,
            approval,
            decision,
            remember,
        } => ClientBody::RespondApproval(RespondApproval {
            session_id: *session.id(),
            approval_id: *approval,
            decision: match decision {
                ApprovalDecision::Approve => Decision::Approve,
                ApprovalDecision::Deny { reason } => Decision::Deny {
                    reason: reason.clone(),
                },
            },
            remember: remember.as_ref().map(wire_rule).transpose()?,
            idempotency_key: key,
        }),
        Mutation::Execute {
            session,
            argv,
            cwd,
            timeout_s,
        } => ClientBody::EnqueueExecute(EnqueueExecute {
            session_id: *session.id(),
            idempotency_key: key,
            item: ExecuteItem {
                argv: argv.clone(),
                cwd: cwd.clone(),
                timeout_s: *timeout_s,
            },
        }),
        Mutation::Commit { session, message } => ClientBody::EnqueueCommit(EnqueueCommit {
            session_id: *session.id(),
            idempotency_key: key,
            item: CommitItem {
                message: message.clone(),
            },
        }),
        Mutation::Apply { session, target } => ClientBody::EnqueueApply(EnqueueApply {
            session_id: *session.id(),
            idempotency_key: key,
            item: ApplyItem {
                target: match target {
                    ApplyTarget::DefaultBranch => protocol::ApplyTarget::DefaultBranch,
                    ApplyTarget::Branch(branch) => protocol::ApplyTarget::Branch(branch.clone()),
                },
            },
        }),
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
    })
}

/// The request body of a read.
pub(crate) fn read_body(read: ReadRequest) -> ClientBody {
    match read {
        ReadRequest::ListApprovals {
            session,
            filter,
            limit,
            ..
        } => ClientBody::ListApprovals(ListApprovals {
            session_id: session,
            state: match filter {
                ApprovalFilter::Pending => protocol::ApprovalFilter::Pending,
                ApprovalFilter::Recent => protocol::ApprovalFilter::Recent,
            },
            limit,
        }),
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
