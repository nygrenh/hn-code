//! Request workers: one per in-flight request, bounded by the request deadline.
use crate::prelude::*;

use std::{sync::Arc, time::Instant};

use catalog::{ArchivedFilter, DeviceStaticPub, PageLimit, SessionFilter, SessionPageCursor};
use master_runtime::{MasterRuntime, PairOutcome};
use protocol::{
    Archived, BlobChunk, BusyScope, ClientBody, Corr, DeviceList, End, ErrorDetail, InviteUri,
    Kind, MasterCaps, MasterInfo, Mode, PageToken, Paired, PairingCode, PreconditionCurrent,
    ProfileList, ProfileRemoved, ProfileUpdated, ProjectList, ProjectUpdated, ProviderKindW,
    ServerBody, SessionPage, SessionSummary, SessionUpdated, StaticPub, StopTargetW, TimeoutOp,
    UnauthorizedReason, UnavailableWhat, WireBytes, WireCodec, WireError,
};
use time_base::Timestamp;

use crate::{
    conn::{Conn, reader::Order},
    wire::{
        errors::{internal, local, malformed_request, wire_error},
        inbound, outbound,
    },
};

mod blob;
mod devices;
mod lifecycle;
mod queue;
mod work;

/// Most tools `MasterInfo` carries.
const MAX_TOOLS: usize = 128;
/// Longest tool description `MasterInfo` carries.
const MAX_TOOL_DESCRIPTION: usize = 512;
/// Most projects one `ProjectList` carries.
const MAX_PROJECTS: u16 = 256;
/// Most profiles one `ProfileList` carries.
const MAX_PROFILES: u16 = 128;
/// Bytes of a session page token: last activity (8) and session id (16).
const PAGE_TOKEN_LEN: usize = 24;

/// Runs one request and answers it, after the previous mutation of the same session.
pub(crate) async fn run(conn: Arc<Conn>, corr: Corr, body: ClientBody, order: Option<Order>) {
    let done = match order {
        Some(Order { previous, done }) => {
            if let Some(mut previous) = previous {
                // A dropped sender also means the previous request finished.
                match previous.wait_for(|finished| *finished).await {
                    Ok(_) | Err(_) => {}
                }
            }
            Some(done)
        }
        None => None,
    };
    let closes_own = devices::closes_own(&conn, &body);
    let deadline = conn.shared.config.parts().request_deadline;
    let result = match tokio::time::timeout(deadline, handle(&conn, body)).await {
        Ok(result) => result,
        Err(_elapsed) => Err(local(
            &ErrorDetail::Timeout {
                op: TimeoutOp::REQUEST,
            },
            "request timed out",
            None,
        )),
    };
    let close = closes_own && result.is_ok();
    conn.complete(corr, result);
    if close {
        // Self-revoke: the reply is queued first, so it is flushed before the Goodbye.
        conn.revoked.cancel();
    }
    if let Some(done) = done {
        done.send_replace(true);
    }
}

/// Maps runtime errors for requests of `kind`.
fn failed(conn: &Conn, kind: Kind) -> impl Fn(master_runtime::Error) -> WireError + '_ {
    move |error| wire_error(&error, kind, None, conn.shared.capacities)
}

fn unavailable_feature() -> WireError {
    local(
        &ErrorDetail::Unavailable {
            what: UnavailableWhat::FEATURE,
        },
        "not supported yet",
        None,
    )
}

fn pairing_rejected() -> WireError {
    local(
        &ErrorDetail::Unauthorized {
            reason: UnauthorizedReason::PAIRING_REJECTED,
        },
        "pairing rejected",
        None,
    )
}

#[expect(clippy::too_many_lines, reason = "one arm per request kind")]
async fn handle(conn: &Conn, body: ClientBody) -> Result<ServerBody, WireError> {
    let runtime: &MasterRuntime = &conn.shared.runtime;
    let kind = body.kind();
    let failed =
        |error: master_runtime::Error| wire_error(&error, kind, None, conn.shared.capacities);
    match body {
        ClientBody::Pair(pair) => self::pair(conn, &pair).await,
        ClientBody::GetMasterInfo(_) => Ok(ServerBody::MasterInfo(master_info(conn))),
        ClientBody::CreateInvite(body) => {
            let command = inbound::create_invite(&body)?;
            let created = runtime
                .create_invite(command, conn.catalog_actor(), Some(body.idempotency_key))
                .await
                .map_err(failed)?
                .value;
            let Some(code) = created.code.as_ref() else {
                return Err(precondition(&PreconditionCurrent::InviteConsumed));
            };
            let endpoints = conn.shared.config.parts().endpoints.clone();
            let Some(link) = crate::admin::invite_link(&created, &endpoints) else {
                return Err(precondition(&PreconditionCurrent::InviteConsumed));
            };
            Ok(ServerBody::InviteCreated(protocol::InviteCreated {
                invite_id: created.invite.parts().invite_id,
                code: PairingCode::from_bytes(*code.as_bytes()),
                master_id: created.master_id,
                master_static_pub: StaticPub::from_bytes(created.master_static_pub),
                endpoints,
                expires_at_ms: outbound::millis(created.invite.parts().expires_at),
                uri: InviteUri::new(link.as_uri()),
            }))
        }
        ClientBody::ListDevices(_) => devices::list_devices(conn).await,
        ClientBody::ListInvites(_) => devices::list_invites(conn).await,
        ClientBody::RevokeInvite(body) => devices::revoke_invite(conn, &body).await,
        ClientBody::RenameDevice(body) => devices::rename_device(conn, &body).await,
        ClientBody::RevokeDevice(body) => devices::revoke_device(conn, &body).await,
        ClientBody::ListProjects(body) => {
            let projects = runtime
                .list_projects(archived(body.include_archived), limit(MAX_PROJECTS)?)
                .await
                .map_err(failed)?;
            let mut list = ProjectList {
                projects: projects.iter().map(outbound::project_info).collect(),
            };
            while !fits(conn, ServerBody::ProjectList(list.clone())) && !list.projects.is_empty() {
                list.projects.truncate(list.projects.len() / 2);
            }
            Ok(ServerBody::ProjectList(list))
        }
        ClientBody::RegisterProject(body) => {
            let command = inbound::register_project(&body)?;
            let path = command.repo_path.clone();
            match runtime
                .register_project(command, conn.catalog_actor(), body.idempotency_key)
                .await
            {
                Ok(outcome) => Ok(ServerBody::ProjectUpdated(ProjectUpdated {
                    project: outbound::project_info(&outcome.value),
                    replayed: outbound::replayed(outcome.replayed),
                })),
                Err(error) => {
                    let existing = registered(runtime, &path).await;
                    Err(wire_error(&error, kind, existing, conn.shared.capacities))
                }
            }
        }
        ClientBody::UpdateProject(body) => {
            let command = inbound::update_project(&body)?;
            let outcome = runtime
                .update_project(command, conn.catalog_actor(), body.idempotency_key)
                .await
                .map_err(failed)?;
            Ok(ServerBody::ProjectUpdated(ProjectUpdated {
                project: outbound::project_info(&outcome.value),
                replayed: outbound::replayed(outcome.replayed),
            }))
        }
        ClientBody::ArchiveProject(body) => {
            let outcome = runtime
                .archive_project(body.project_id, conn.catalog_actor(), body.idempotency_key)
                .await
                .map_err(failed)?;
            Ok(ServerBody::ProjectUpdated(ProjectUpdated {
                project: outbound::project_info(&outcome.value),
                replayed: outbound::replayed(outcome.replayed),
            }))
        }
        ClientBody::UnarchiveProject(body) => {
            let revision = inbound::revision(body.expected_revision)?;
            let outcome = runtime
                .unarchive_project(
                    body.project_id,
                    revision,
                    conn.catalog_actor(),
                    body.idempotency_key,
                )
                .await
                .map_err(failed)?;
            Ok(ServerBody::ProjectUpdated(ProjectUpdated {
                project: outbound::project_info(&outcome.value),
                replayed: outbound::replayed(outcome.replayed),
            }))
        }
        ClientBody::CreateSession(body) => {
            let command = inbound::create_session(&body)?;
            let outcome = runtime
                .create_session(command, conn.catalog_actor(), body.idempotency_key)
                .await
                .map_err(failed)?;
            Ok(ServerBody::SessionUpdated(SessionUpdated {
                session: outbound::session_summary(&outcome.value),
                replayed: outbound::replayed(outcome.replayed),
            }))
        }
        ClientBody::RenameSession(body) => {
            let title = inbound::title(&body.title)?;
            let accepted = runtime
                .rename_session(
                    body.session_id,
                    title,
                    conn.catalog_actor(),
                    body.idempotency_key,
                )
                .await
                .map_err(failed)?;
            let entry = runtime.get_session(body.session_id).await.map_err(failed)?;
            Ok(ServerBody::SessionUpdated(SessionUpdated {
                session: outbound::session_summary(&entry),
                replayed: outbound::replayed(accepted.replayed),
            }))
        }
        ClientBody::ReopenSession(body) => {
            runtime
                .reopen_session(body.session_id)
                .await
                .map_err(failed)?;
            let entry = runtime.get_session(body.session_id).await.map_err(failed)?;
            Ok(ServerBody::SessionUpdated(SessionUpdated {
                session: outbound::session_summary(&entry),
                replayed: protocol::Replayed::No,
            }))
        }
        ClientBody::ListSessions(body) => {
            let filter = SessionFilter {
                project: body.project_id,
                archived: archived(body.include_archived),
            };
            let after = body.after.as_ref().map(page_cursor).transpose()?;
            let page = runtime
                .list_sessions(filter, after, limit(body.limit)?)
                .await
                .map_err(failed)?;
            let next = page
                .next
                .map(|cursor| page_token(cursor.last_activity_at.unix_millis(), cursor.session_id));
            Ok(ServerBody::SessionPage(pack_sessions(
                conn,
                page.items.iter().map(outbound::session_summary).collect(),
                next,
            )))
        }
        ClientBody::GetSession(body) => work::session_detail(conn, body.session_id).await,
        ClientBody::ListProfiles(_) => {
            let profiles = runtime
                .list_profiles(limit(MAX_PROFILES)?)
                .await
                .map_err(failed)?;
            Ok(ServerBody::ProfileList(ProfileList {
                profiles: profiles
                    .iter()
                    .map(|listing| {
                        outbound::profile_info(&listing.profile, listing.used_by_sessions)
                    })
                    .collect(),
                title_profile: runtime.title_profile().await.map_err(failed)?,
            }))
        }
        ClientBody::AddProfile(body) => {
            let key = body.idempotency_key;
            let command = inbound::add_profile(body)?;
            let outcome = runtime
                .add_profile(command, conn.catalog_actor(), key)
                .await
                .map_err(failed)?;
            Ok(ServerBody::ProfileUpdated(ProfileUpdated {
                profile: outbound::profile_info(&outcome.value, 0),
                replayed: outbound::replayed(outcome.replayed),
            }))
        }
        ClientBody::SetProfileSecret(body) => {
            let secret = inbound::provider_secret(&body.secret)?;
            let outcome = runtime
                .set_profile_secret(
                    body.profile_id,
                    secret,
                    conn.catalog_actor(),
                    body.idempotency_key,
                )
                .await
                .map_err(failed)?;
            Ok(ServerBody::ProfileUpdated(ProfileUpdated {
                profile: outbound::profile_info(&outcome.value, 0),
                replayed: outbound::replayed(outcome.replayed),
            }))
        }
        ClientBody::RemoveProfile(body) => {
            let outcome = runtime
                .remove_profile(body.profile_id, conn.catalog_actor(), body.idempotency_key)
                .await
                .map_err(failed)?;
            Ok(ServerBody::ProfileRemoved(ProfileRemoved {
                profile_id: body.profile_id,
                replayed: outbound::replayed(outcome.replayed),
            }))
        }
        ClientBody::EnqueueTurn(body) => {
            let request = inbound::enqueue_turn(&body, conn.queue_actor())?;
            let adoption = queue::Adoption::of(
                conn,
                body.session_id,
                &body.item.content,
                &body.item.attachments,
            )
            .await?;
            queue::enqueue_message(conn, kind, body.session_id, request, adoption).await
        }
        ClientBody::Stop(body) => {
            let request = inbound::stop(&body, conn.queue_actor());
            let accepted = runtime
                .stop(body.session_id, request)
                .await
                .map_err(failed)?;
            Ok(ServerBody::StopAccepted(protocol::StopAccepted {
                stop_item_id: accepted.stop_item,
                targets: accepted
                    .targets
                    .iter()
                    .map(|target| StopTargetW {
                        item_id: target.item,
                        state: outbound::item_state_kind(target.state),
                    })
                    .collect(),
                replayed: outbound::replayed(accepted.replayed),
            }))
        }
        ClientBody::EnqueueExecute(body) => {
            let request = inbound::enqueue_execute(&body, conn.queue_actor())?;
            work::enqueue(conn, kind, body.session_id, request).await
        }
        ClientBody::EnqueueCommit(body) => {
            let request = inbound::enqueue_commit(&body, conn.queue_actor())?;
            work::enqueue(conn, kind, body.session_id, request).await
        }
        ClientBody::EnqueueApply(body) => {
            let request = inbound::enqueue_apply(&body, conn.queue_actor())?;
            work::enqueue(conn, kind, body.session_id, request).await
        }
        ClientBody::EnqueueRegenerate(body) => {
            let request = inbound::regenerate(&body, conn.queue_actor())?;
            work::enqueue(conn, kind, body.session_id, request).await
        }
        ClientBody::EnqueueEditAndResend(body) => {
            let request = inbound::edit_and_resend(&body, conn.queue_actor())?;
            let adoption = queue::Adoption::of(
                conn,
                body.session_id,
                &body.item.content,
                &body.item.attachments,
            )
            .await?;
            queue::enqueue_message(conn, kind, body.session_id, request, adoption).await
        }
        ClientBody::EnqueueRetry(body) => queue::retry(conn, &body).await,
        ClientBody::MoveQueueItem(body) => queue::move_item(conn, &body).await,
        ClientBody::ReplaceQueueItem(body) => queue::replace(conn, &body).await,
        ClientBody::SetQueueItemOptions(body) => queue::set_options(conn, &body).await,
        ClientBody::CancelQueueItem(body) => queue::cancel(conn, &body).await,
        ClientBody::ListQueue(body) => queue::list(conn, &body).await,
        ClientBody::GetWorkItem(body) => queue::work_item(conn, &body).await,
        ClientBody::EnqueueSetActiveBranch(body) => {
            let request = inbound::set_active_branch(&body, conn.queue_actor())?;
            work::enqueue(conn, kind, body.session_id, request).await
        }
        ClientBody::EnqueueSetPolicy(body) => {
            let request = inbound::set_policy(&body, conn.queue_actor())?;
            work::enqueue(conn, kind, body.session_id, request).await
        }
        ClientBody::EnqueueGenerateTitle(body) => work::generate_title(conn, &body).await,
        ClientBody::ArchiveSession(body) => lifecycle::archive(conn, &body).await,
        ClientBody::UnarchiveSession(body) => lifecycle::unarchive(conn, &body).await,
        ClientBody::DeleteSession(body) => lifecycle::delete(conn, &body).await,
        ClientBody::SearchSessions(body) => lifecycle::search(conn, &body).await,
        ClientBody::RespondApproval(body) => work::respond_approval(conn, &body).await,
        ClientBody::ListApprovals(body) => work::list_approvals(conn, &body).await,
        ClientBody::ReadBlob(body) => blob::read(conn, &body).await,
        ClientBody::PutBlobBegin(body) => blob::begin(conn, &body).await,
        ClientBody::PutBlobChunk(body) => blob::chunk(conn, body).await,
        ClientBody::PutBlobFinish(body) => blob::finish(conn, &body).await,
        ClientBody::PutBlobAbort(body) => blob::abort(conn, &body).await,
        _ => Err(unavailable_feature()),
    }
}

async fn pair(conn: &Conn, body: &protocol::Pair) -> Result<ServerBody, WireError> {
    if conn.device().is_some() {
        return Err(malformed_request("pair"));
    }
    let admission = &conn.shared.admission;
    if let Err(wait) = admission.pairing_attempt(conn.peer_key, conn.peer_addr, Instant::now()) {
        return Err(local(
            &ErrorDetail::Busy {
                scope: BusyScope::PAIRING_THROTTLE,
            },
            "too many pairing attempts",
            Some(u32::try_from(wait.as_millis()).unwrap_or(u32::MAX)),
        ));
    }
    let request = inbound::pair(body, DeviceStaticPub::from_bytes(conn.peer_key))?;
    let device = match conn.shared.runtime.redeem_invite(request).await {
        Ok(PairOutcome::Paired(device)) => device,
        Ok(PairOutcome::Rejected(_)) => return Err(pairing_rejected()),
        Err(error) => {
            return Err(wire_error(&error, Kind::PAIR, None, conn.shared.capacities));
        }
    };
    let parts = device.parts();
    {
        let mut peer = conn.peer();
        peer.device = Some((parts.device_id, parts.name.as_str().to_owned()));
        peer.unpaired = None;
        peer.slot = admission.device(parts.device_id, conn.revoked.clone()).ok();
    }
    Ok(ServerBody::Paired(Paired {
        master_id: conn.shared.master_id,
        device_id: parts.device_id,
        device_name: parts.name.as_str().to_owned(),
        capabilities: crate::conn::bootstrap::paired_capabilities(),
        limits: conn.paired_limits(),
    }))
}

fn master_info(conn: &Conn) -> MasterInfo {
    let parts = conn.shared.config.parts();
    MasterInfo {
        master_id: conn.shared.master_id,
        name: parts.master_name.clone(),
        provider_kinds: parts
            .provider_kinds
            .iter()
            .map(|kind| ProviderKindW {
                kind: kind.clone(),
                label: kind.clone(),
            })
            .collect(),
        modes: vec![Mode::ASK, Mode::PLAN, Mode::AGENT],
        tools: conn
            .shared
            .runtime
            .offered_tools()
            .into_iter()
            .take(MAX_TOOLS)
            .map(|tool| protocol::ToolInfoW {
                effects: tool
                    .effects
                    .into_iter()
                    .map(outbound::tool_effect)
                    .collect(),
                description: outbound::truncate(&tool.description, MAX_TOOL_DESCRIPTION),
                name: tool.name,
            })
            .collect(),
        caps: MasterCaps {
            max_executing_sessions: u16::try_from(conn.shared.capacities.max_executing_sessions)
                .unwrap_or(u16::MAX),
            max_processes: u16::try_from(conn.shared.capacities.process_slots).unwrap_or(u16::MAX),
        },
        ext: Vec::new(),
    }
}

fn precondition(current: &PreconditionCurrent) -> WireError {
    match current.to_open() {
        Ok(current) => local(
            &ErrorDetail::PreconditionFailed { current },
            "precondition failed",
            None,
        ),
        Err(_unencodable) => internal("precondition not encoded"),
    }
}

fn limit(value: u16) -> Result<PageLimit, WireError> {
    PageLimit::try_from(value).map_err(|_rejected| malformed_request("limit"))
}

const fn archived(include: Archived) -> ArchivedFilter {
    match include {
        Archived::Yes => ArchivedFilter::Include,
        Archived::No => ArchivedFilter::Exclude,
    }
}

fn page_token(last_activity_ms: i64, session: id_base::SessionId) -> PageToken {
    let mut bytes = Vec::with_capacity(PAGE_TOKEN_LEN);
    bytes.extend_from_slice(&last_activity_ms.to_be_bytes());
    bytes.extend_from_slice(session.as_bytes());
    PageToken::new(WireBytes::new(bytes))
}

fn page_cursor(token: &PageToken) -> Result<SessionPageCursor, WireError> {
    let bytes = token.as_bytes();
    let (millis, id) = bytes
        .split_at_checked(8)
        .ok_or_else(|| malformed_request("after"))?;
    let millis: [u8; 8] = millis
        .try_into()
        .map_err(|_short| malformed_request("after"))?;
    let id: [u8; 16] = id.try_into().map_err(|_short| malformed_request("after"))?;
    Ok(SessionPageCursor {
        last_activity_at: Timestamp::from_unix_millis(i64::from_be_bytes(millis))
            .map_err(|_invalid| malformed_request("after"))?,
        session_id: id_base::SessionId::from_bytes(id),
    })
}

fn fits(conn: &Conn, body: ServerBody) -> bool {
    conn.frame(Corr(1), protocol::SubId(0), body).is_ok()
}

/// Trims a page to the encoded frame budget; the token then resumes after the last row kept.
fn pack_sessions(
    conn: &Conn,
    mut sessions: Vec<SessionSummary>,
    next: Option<PageToken>,
) -> SessionPage {
    let mut page = SessionPage {
        sessions: sessions.clone(),
        next,
    };
    while !fits(conn, ServerBody::SessionPage(page.clone())) && sessions.len() > 1 {
        sessions.truncate(sessions.len() / 2);
        page = SessionPage {
            next: sessions
                .last()
                .map(|last| page_token(last.last_activity_ms.0, last.session_id)),
            sessions: sessions.clone(),
        };
    }
    page
}

/// The project already registered at `path`, for `precondition_failed{already_registered}`.
async fn registered(runtime: &MasterRuntime, path: &std::path::Path) -> Option<id_base::ProjectId> {
    let canonical = tokio::fs::canonicalize(path).await.ok()?;
    let canonical = canonical.to_str()?;
    let projects = runtime
        .list_projects(
            ArchivedFilter::Include,
            PageLimit::try_from(PageLimit::MAX).ok()?,
        )
        .await
        .ok()?;
    projects
        .iter()
        .find(|project| project.repo_path.as_str() == canonical)
        .map(|project| project.project_id)
}
