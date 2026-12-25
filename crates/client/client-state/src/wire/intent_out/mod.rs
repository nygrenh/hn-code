//! View-level intents to client DTOs.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::IdempotencyKey;
use protocol::{
    AddProfile, AllowRuleSpecW, ArchiveProject, ArchiveSession, Archived, BlobRefW, ClientBody,
    CreateInvite, CreateSession, Decision, DeleteSession, GetMasterInfo, GetSession, GetWorkItem,
    ListApprovals, ListDevices, ListInvites, ListProfiles, ListProjects, ListQueue, ListSessions,
    MAX_INLINE_TEXT, MAX_PREVIEW, MAX_UPLOAD, MessageContent, PageToken, PlanAnswerW, ReadBlob,
    RegisterProject, RenameDevice, RenameSession, RespondApproval, RespondPlan, RevokeDevice,
    RevokeInvite, SearchSessions, SessionPolicySpec, UnarchiveProject, UnarchiveSession,
    UpdateProfile, UpdateProject, WireBytes, WireDigest,
};

use crate::outbox::MESSAGE_MEDIA_TYPE;
use crate::view::{
    AllowRule, ApprovalDecision, ApprovalFilter, Delivery, IncludeArchived, IntentFailure, Mode,
    ModelServerView, Mutation, PlanAnswer, ReadRequest, RuleMatcher, SessionDefaults,
    SessionPolicyChoice, TurnOverrides,
};

mod provider;
mod work;

pub(crate) fn wire_server(server: ModelServerView) -> protocol::ModelServerW {
    protocol::ModelServerW {
        address: server.address,
        settings: protocol::ModelServerSettingsW {
            requests_at_once: server.settings.requests_at_once,
            order: protocol::QueueOrderCode::new(server.settings.order.code()),
            first_token_secs: server.settings.first_token_secs,
        },
    }
}

pub(crate) fn wire_defaults(defaults: SessionDefaults) -> protocol::SessionDefaultsW {
    protocol::SessionDefaultsW {
        mode: wire_mode(defaults.mode),
        default_profile: defaults.default_profile,
        edit: protocol::Permission::new(defaults.edit.code()),
        run_commands: protocol::Permission::new(defaults.run_commands.code()),
    }
}

pub(crate) fn wire_mode(mode: Mode) -> protocol::Mode {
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

const fn wire_delivery(delivery: Delivery) -> protocol::Delivery {
    match delivery {
        Delivery::NextTurn => protocol::Delivery::NextTurn,
        Delivery::Steer => protocol::Delivery::Steer,
    }
}

fn wire_policy(policy: SessionPolicyChoice) -> SessionPolicySpec {
    SessionPolicySpec {
        mode: policy.mode.map(wire_mode),
        default_profile: policy.default_profile,
    }
}

fn wire_rule(rule: &AllowRule, field: &str) -> Result<AllowRuleSpecW, IntentFailure> {
    let matcher = match &rule.matcher {
        RuleMatcher::Any => protocol::RuleMatcher::Any,
        RuleMatcher::ArgvPrefix(argv) => protocol::RuleMatcher::ArgvPrefix(argv.clone()),
        RuleMatcher::PathGlob(glob) => protocol::RuleMatcher::PathGlob(glob.clone()),
    };
    let matcher = matcher
        .to_open()
        .map_err(|_error| IntentFailure::InvalidRequest {
            field: field.to_owned(),
        })?;
    Ok(AllowRuleSpecW {
        tool: rule.tool.clone(),
        effect: protocol::ToolEffect::new(rule.effect.code()),
        matcher,
        environment: rule
            .environment
            .map(|identity| protocol::WireDigest::from_bytes(identity.into_bytes())),
    })
}

/// The longest prefix of `text` of at most `max` bytes that ends on a char boundary.
pub(crate) fn utf8_prefix(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or_default().to_owned()
}

/// Message content: inline, or the uploaded blob with a UTF-8 safe preview.
fn content(text: &str, blob: Option<&BlobRefW>) -> MessageContent {
    match blob {
        Some(blob) => MessageContent::Blob {
            blob: blob.clone(),
            preview: utf8_prefix(text, MAX_PREVIEW),
        },
        None => MessageContent::Inline {
            markdown: text.to_owned(),
        },
    }
}

/// The request body of one send; every send of a change uses the same `key`.
/// `blob` replaces the change's text once it was uploaded.
///
/// Fails only for a value the wire cannot carry; nothing is sent then.
pub(crate) fn mutation_body(
    mutation: &Mutation,
    key: IdempotencyKey,
    blob: Option<&BlobRefW>,
) -> Result<ClientBody, IntentFailure> {
    if let Some(body) = work::work_body(mutation, key, blob)? {
        return Ok(body);
    }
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
            remember: remember
                .as_ref()
                .map(|rule| wire_rule(rule, "remember"))
                .transpose()?,
            idempotency_key: key,
        }),
        Mutation::RespondPlan {
            session,
            plan,
            expected_leaf,
            answer,
        } => ClientBody::RespondPlan(RespondPlan {
            session_id: *session.id(),
            plan_id: *plan,
            expected_leaf: *expected_leaf,
            answer: match answer {
                PlanAnswer::Accept { start, note } => PlanAnswerW::Accept {
                    start: protocol::PlanStart::new(start.code()),
                    note: note.clone(),
                },
                PlanAnswer::Reject => PlanAnswerW::Reject,
            },
            idempotency_key: key,
        }),
        Mutation::RespondSummaryChoice {
            session,
            choice,
            writer,
        } => ClientBody::RespondSummaryChoice(protocol::RespondSummaryChoice {
            session_id: *session.id(),
            choice_id: *choice,
            writer: protocol::SummaryWriterCode::new(writer.code()),
            idempotency_key: key,
        }),
        Mutation::RegisterProject {
            name, repo_path, ..
        } => ClientBody::RegisterProject(RegisterProject {
            name: name.clone(),
            repo_path: repo_path.clone(),
            idempotency_key: key,
        }),
        Mutation::UpdateProject {
            project,
            expected_revision,
            name,
        } => ClientBody::UpdateProject(UpdateProject {
            project_id: *project.id(),
            expected_revision: *expected_revision,
            name: name.clone(),
            idempotency_key: key,
        }),
        Mutation::ArchiveProject { project } => ClientBody::ArchiveProject(ArchiveProject {
            project_id: *project.id(),
            idempotency_key: key,
        }),
        Mutation::UnarchiveProject {
            project,
            expected_revision,
        } => ClientBody::UnarchiveProject(UnarchiveProject {
            project_id: *project.id(),
            expected_revision: *expected_revision,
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
        Mutation::ArchiveSession { session } => ClientBody::ArchiveSession(ArchiveSession {
            session_id: *session.id(),
            idempotency_key: key,
        }),
        Mutation::UnarchiveSession { session } => ClientBody::UnarchiveSession(UnarchiveSession {
            session_id: *session.id(),
            idempotency_key: key,
        }),
        Mutation::DeleteSession { session } => ClientBody::DeleteSession(DeleteSession {
            session_id: *session.id(),
            idempotency_key: key,
        }),
        Mutation::AddProfile {
            name,
            provider,
            model,
            base_url,
            params,
            secret,
            ..
        } => {
            let (provider_kind, openrouter) = provider::wire_provider(provider);
            ClientBody::AddProfile(AddProfile {
                name: name.clone(),
                provider_kind,
                model: model.clone(),
                base_url: base_url.clone(),
                params: provider::wire_params(params),
                openrouter,
                secret: secret.as_ref().map(crate::view::SecretBytes::to_wire),
                idempotency_key: key,
            })
        }
        Mutation::UpdateProfile {
            profile,
            expected_revision,
            name,
            model,
            base_url,
            params,
            openrouter,
            ..
        } => ClientBody::UpdateProfile(UpdateProfile {
            profile_id: *profile,
            expected_revision: *expected_revision,
            name: name.clone(),
            model: model.clone(),
            base_url: provider::wire_base_url(base_url),
            params: params.as_ref().map(provider::wire_params),
            openrouter: openrouter.as_deref().map(provider::wire_openrouter),
            idempotency_key: key,
        }),
        Mutation::SetProfileSecret {
            profile, secret, ..
        } => ClientBody::SetProfileSecret(protocol::SetProfileSecret {
            profile_id: *profile,
            secret: secret.to_wire(),
            idempotency_key: key,
        }),
        Mutation::CreateInvite { label, ttl_s, .. } => ClientBody::CreateInvite(CreateInvite {
            label: label.clone(),
            ttl_s: *ttl_s,
            idempotency_key: key,
        }),
        Mutation::RevokeInvite { invite, .. } => ClientBody::RevokeInvite(RevokeInvite {
            invite_id: *invite,
            idempotency_key: key,
        }),
        Mutation::RenameDevice { device, name, .. } => ClientBody::RenameDevice(RenameDevice {
            device_id: *device,
            name: name.clone(),
            idempotency_key: key,
        }),
        Mutation::RevokeDevice { device, .. } => ClientBody::RevokeDevice(RevokeDevice {
            device_id: *device,
            idempotency_key: key,
        }),
        // Every work and queue mutation was built above.
        Mutation::SendTurn { .. }
        | Mutation::Regenerate { .. }
        | Mutation::EditAndResend { .. }
        | Mutation::Retry { .. }
        | Mutation::SetActiveBranch { .. }
        | Mutation::Summarise { .. }
        | Mutation::SelectContextRoot { .. }
        | Mutation::SetPolicy { .. }
        | Mutation::GenerateTitle { .. }
        | Mutation::MoveQueueItem { .. }
        | Mutation::ReplaceQueueItem { .. }
        | Mutation::SetQueueItemOptions { .. }
        | Mutation::CancelQueueItem { .. }
        | Mutation::Stop { .. }
        | Mutation::Execute { .. } => {
            return Err(IntentFailure::InvalidRequest {
                field: String::from("mutation"),
            });
        }
    })
}

/// The body a change is checked with when queued: long text is checked as the
/// blob it will become, since the codec deciding the upload is not known yet.
pub(crate) fn intent_body(
    mutation: &Mutation,
    key: IdempotencyKey,
) -> Result<ClientBody, IntentFailure> {
    let placeholder = match mutation.text() {
        Some(text) if u64::try_from(text.len()).unwrap_or(u64::MAX) > MAX_UPLOAD => {
            return Err(IntentFailure::InvalidRequest {
                field: String::from("markdown"),
            });
        }
        Some(text) if text.len() > MAX_INLINE_TEXT => Some(BlobRefW {
            digest: WireDigest::from_bytes([0; 32]),
            size: u64::try_from(text.len()).unwrap_or(u64::MAX),
            media_type: String::from(MESSAGE_MEDIA_TYPE),
        }),
        _ => None,
    };
    mutation_body(mutation, key, placeholder.as_ref())
}

/// The request body of a read.
pub(crate) fn read_body(read: ReadRequest) -> ClientBody {
    match read {
        ReadRequest::ReadChildren {
            session,
            parent,
            cursor,
            byte_limit,
        } => ClientBody::ReadChildren(protocol::ReadChildren {
            session_id: *session.id(),
            parent,
            byte_limit,
            cursor: cursor.map(|cursor| protocol::ChildCursorW {
                session_id: *session.id(),
                parent,
                high_water: cursor.high_water,
                next_ordinal: cursor.next_ordinal,
            }),
        }),
        ReadRequest::ReadScripts {
            session,
            turn,
            cursor,
            byte_limit,
        } => ClientBody::ReadScripts(protocol::ReadScripts {
            session_id: *session.id(),
            turn,
            byte_limit,
            cursor: cursor.map(|cursor| protocol::ScriptCursorW {
                session_id: *session.id(),
                turn,
                high_water: cursor.high_water,
                after: cursor.after,
            }),
        }),
        ReadRequest::ReadSummaryChoice { session, choice } => {
            ClientBody::ReadSummaryChoice(protocol::ReadSummaryChoice {
                session_id: *session.id(),
                choice_id: choice,
            })
        }
        ReadRequest::ListScratch {
            session,
            path,
            after,
            limit,
        } => ClientBody::ListScratch(protocol::ListScratch {
            session_id: *session.id(),
            path,
            after: after.map(super::scratch::cursor),
            limit,
        }),
        ReadRequest::ReadScratch {
            session,
            path,
            offset,
            len,
            stamp,
        } => ClientBody::ReadScratch(protocol::ReadScratch {
            session_id: *session.id(),
            path,
            offset,
            len,
            stamp: stamp.map(|stamp| WireDigest::from_bytes(stamp.0.into_bytes())),
        }),
        ReadRequest::ReadToolArgs {
            session,
            of,
            offset,
            len,
        } => ClientBody::ReadToolArgs(protocol::ReadToolArgs {
            session_id: *session.id(),
            of: match of {
                crate::view::ToolArgsOf::Approval(id) => protocol::ToolArgsOf::Approval(id),
                crate::view::ToolArgsOf::Call(id) => protocol::ToolArgsOf::Call(id),
            },
            offset,
            len,
        }),
        ReadRequest::ListApprovals {
            session,
            filter,
            before,
            limit,
            ..
        } => ClientBody::ListApprovals(ListApprovals {
            session_id: session,
            state: match filter {
                ApprovalFilter::Pending => protocol::ApprovalFilter::Pending,
                ApprovalFilter::Recent => protocol::ApprovalFilter::Recent,
            },
            before,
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
        ReadRequest::SearchSessions {
            query,
            project,
            include_archived,
            limit,
            ..
        } => ClientBody::SearchSessions(SearchSessions {
            query,
            project_id: project,
            include_archived: wire_archived(include_archived),
            limit,
        }),
        ReadRequest::ListQueue {
            session,
            include_terminal,
        } => ClientBody::ListQueue(ListQueue {
            session_id: *session.id(),
            include_terminal,
        }),
        ReadRequest::GetWorkItem { session, item } => ClientBody::GetWorkItem(GetWorkItem {
            session_id: *session.id(),
            item_id: item,
        }),
        ReadRequest::GetSession(session) => ClientBody::GetSession(GetSession {
            session_id: *session.id(),
        }),
        ReadRequest::ListProfiles(_) => ClientBody::ListProfiles(ListProfiles {}),
        ReadRequest::GetSessionDefaults(_) => {
            ClientBody::GetSessionDefaults(protocol::GetSessionDefaults {})
        }
        ReadRequest::GetProjectEnvironment(project) => {
            ClientBody::GetProjectEnvironment(protocol::GetProjectEnvironment {
                project_id: *project.id(),
            })
        }
        ReadRequest::InspectEnvironment(project) => {
            ClientBody::InspectEnvironment(protocol::InspectEnvironment {
                project_id: *project.id(),
            })
        }
        ReadRequest::ListDevices(_) => ClientBody::ListDevices(ListDevices {}),
        ReadRequest::ListInvites(_) => ClientBody::ListInvites(ListInvites {}),
        ReadRequest::GetMasterInfo(_) => ClientBody::GetMasterInfo(GetMasterInfo {}),
        ReadRequest::ListModels(_, query) => ClientBody::ListModels(provider::list_models(query)),
        ReadRequest::ListLocalModels(_, profile_id) => {
            ClientBody::ListLocalModels(provider::list_local_models(profile_id))
        }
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
