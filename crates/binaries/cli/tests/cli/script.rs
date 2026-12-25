//! The fake master's answers: fixed catalog rows and one scripted session.

use client_state::re_exports::{
    ApprovalId, AttemptId, BlockId, DeviceId, ItemId, MasterId, MessageId, ProjectId, SessionId,
    ToolCallId, TurnId,
};
use event_records::{
    Actor, AutoHold, BlockCompleted, BlockKind, BlockStarted, ChainLink, Content, EncodedRecord,
    EventBody, EventRecord, ExtList, Mode as RecordMode, ModelCallCompleted, ModelCallStatus,
    RecordMeta, SessionCreated, TurnFinished, TurnOrigin, TurnStarted, Usage, UserMessage,
    WorkspaceActionFinished, WorkspaceActionStarted, WorkspaceOutcome,
    re_exports::{EventId, PicoUsd, Timestamp},
};
use protocol::{
    ApprovalList, ApprovalOutcome, ApprovalResponded, ApprovalState, ApprovalSummaryW, Archived,
    Availability, ClientBody, Corr, EndReason, Enqueued, ErrorDetail, FeedCursor, ItemKind,
    ItemState, ItemStateW, LaneKind, LaneW, Live, Page, Paired, PairingCode, Pong,
    PreconditionCurrent, ProjectInfo, ProjectList, ProjectUpdated, Replayed, ServerBody,
    SessionEvents, SessionFlags, SessionListSnapshotPage, SessionPage, SessionStatus,
    SessionSummary, SessionUpdated, StopAccepted, StopTargetW, SubHead, SubId, Subscribed,
    SubscriptionEnded, TitleSource, ToolEffect, UnauthorizedReason, UnixMillis, WireActor,
    WireBytes, WireError, WireEvent, WireEventHash, WorkItemSummary,
};

use crate::fake::{Commit, Reply, Shared, granted};

pub(crate) const PROJECT: ProjectId = ProjectId::from_bytes([3; 16]);
/// A project with no active session: archiving it succeeds. `PROJECT` has one.
pub(crate) const IDLE_PROJECT: ProjectId = ProjectId::from_bytes([4; 16]);
/// An archived project at revision 3, listed only with archived projects.
pub(crate) const ARCHIVED_PROJECT: ProjectId = ProjectId::from_bytes([6; 16]);
pub(crate) const SESSION: SessionId = SessionId::from_bytes([1; 16]);
pub(crate) const ITEM: ItemId = ItemId::from_bytes([21; 16]);
pub(crate) const STOP_ITEM: ItemId = ItemId::from_bytes([22; 16]);
/// The workspace item every Execute enqueues; the chain
/// records it as a finished Execute.
pub(crate) const EXEC_ITEM: ItemId = ItemId::from_bytes([25; 16]);
/// What the scripted Execute printed.
pub(crate) const EXEC_OUTPUT: &str = "tests passed";
/// A pending approval this client may answer.
pub(crate) const APPROVAL: ApprovalId = ApprovalId::from_bytes([40; 16]);
/// An approval another device already denied.
pub(crate) const LATE_APPROVAL: ApprovalId = ApprovalId::from_bytes([41; 16]);
/// The device that won the race for `LATE_APPROVAL`.
pub(crate) const WINNER: DeviceId = DeviceId::from_bytes([42; 32]);
pub(crate) const TURN: TurnId = TurnId::from_bytes([20; 16]);
const BLOCK: BlockId = BlockId::from_bytes([30; 16]);
/// The model OpenRouter reports for the scripted round; the turn asked for `gpt`.
pub(crate) const SERVED_MODEL: &str = "openai/gpt-5-mini";
/// The scripted turn's cost: $0.0042.
const COST_PICO: u64 = 4_200_000_000;
/// The scripted assistant reply.
pub(crate) const REPLY: &str = "Hello from the fake.\nSecond line.";

pub(crate) fn respond(
    shared: &Shared,
    peer: [u8; 32],
    (corr, sub): (Corr, SubId),
    body: &ClientBody,
) -> Vec<Reply> {
    if shared.options.scripts
        && let Some(replies) = crate::calls_script::respond(shared, (corr, sub), body)
    {
        return replies;
    }
    if let Some(stage) = shared.options.plan
        && let Some(replies) = crate::plans_script::respond(shared, stage, (corr, sub), body)
    {
        return replies;
    }
    if let Some(stage) = shared.options.choice
        && let Some(replies) = crate::choices_script::respond(shared, stage, (corr, sub), body)
    {
        return replies;
    }
    if let Some(writes) = shared.options.summaries
        && let Some(replies) = crate::summaries_script::respond(shared, writes, (corr, sub), body)
    {
        return replies;
    }
    let reply = |body| vec![(corr, SubId(0), body)];
    match body {
        ClientBody::GetMasterInfo(_) => reply(ServerBody::MasterInfo(protocol::MasterInfo {
            master_id: shared.master_id(),
            name: "fixture".to_owned(),
            provider_kinds: Vec::new(),
            modes: vec![
                protocol::Mode::ASK,
                protocol::Mode::PLAN,
                protocol::Mode::AGENT,
            ],
            tools: Vec::new(),
            caps: protocol::MasterCaps {
                max_executing_sessions: 1,
                max_processes: 1,
            },
            ext: Vec::new(),
        })),
        ClientBody::Ping(ping) => reply(ServerBody::Pong(Pong {
            nonce: ping.nonce,
            server_time_ms: UnixMillis(0),
        })),
        ClientBody::Pair(pair) => {
            let (invite, code) = shared.options.invite;
            if pair.invite_id != invite || pair.code != PairingCode::from_bytes(code) {
                let detail = ErrorDetail::Unauthorized {
                    reason: UnauthorizedReason::PAIRING_REJECTED,
                };
                return reply(ServerBody::WireError(
                    WireError::new(&detail, "pairing rejected", None).unwrap(),
                ));
            }
            shared.paired.lock().unwrap().insert(peer);
            reply(ServerBody::Paired(Paired {
                master_id: shared.master_id(),
                device_id: DeviceId::from_static_pub(&peer),
                device_name: pair.device_name.clone(),
                capabilities: granted(),
                limits: protocol::LimitsW::paired(protocol::WireCodec::Postcard, 45_000),
            }))
        }
        ClientBody::SubscribeSessionList(_) => vec![
            (
                corr,
                SubId(0),
                ServerBody::Subscribed(Subscribed {
                    head: SubHead::Feed { head_seq: 1 },
                }),
            ),
            (
                Corr(0),
                sub,
                ServerBody::SessionListSnapshotPage(SessionListSnapshotPage {
                    page: Page::Last,
                    projects: vec![project()],
                    sessions: vec![session()],
                    cursor: FeedCursor { seq: 1 },
                }),
            ),
        ],
        ClientBody::RegisterProject(register) => {
            let mut project = project();
            project.name.clone_from(&register.name);
            project.repo_path.clone_from(&register.repo_path);
            reply(ServerBody::ProjectUpdated(ProjectUpdated {
                project,
                replayed: Replayed::No,
            }))
        }
        ClientBody::UpdateProject(update) => {
            shared
                .seen
                .lock()
                .unwrap()
                .push(crate::fake::Seen::UpdateProject {
                    expected: update.expected_revision,
                    name: update.name.clone(),
                });
            let mut project = project();
            if update.expected_revision != project.revision {
                return reply(crate::queue_script::precondition(
                    &PreconditionCurrent::Revision(project.revision),
                    "project revision is stale",
                ));
            }
            if let Some(name) = &update.name {
                project.name.clone_from(name);
            }
            project.revision += 1;
            reply(ServerBody::ProjectUpdated(ProjectUpdated {
                project,
                replayed: Replayed::No,
            }))
        }
        ClientBody::ArchiveProject(archive) => {
            shared
                .seen
                .lock()
                .unwrap()
                .push(crate::fake::Seen::ArchiveProject(archive.project_id));
            if archive.project_id != IDLE_PROJECT {
                return reply(crate::queue_script::precondition(
                    &PreconditionCurrent::ActiveSessions(1),
                    "project has active sessions",
                ));
            }
            let mut project = project();
            project.project_id = IDLE_PROJECT;
            project.archived = Archived::Yes;
            reply(ServerBody::ProjectUpdated(ProjectUpdated {
                project,
                replayed: Replayed::No,
            }))
        }
        ClientBody::ListProjects(list) => {
            let mut projects = vec![project()];
            if list.include_archived == Archived::Yes {
                projects.push(archived_project());
            }
            reply(ServerBody::ProjectList(ProjectList { projects }))
        }
        ClientBody::UnarchiveProject(unarchive) => {
            shared
                .seen
                .lock()
                .unwrap()
                .push(crate::fake::Seen::UnarchiveProject {
                    project: unarchive.project_id,
                    expected: unarchive.expected_revision,
                });
            let mut project = match unarchive.project_id {
                ARCHIVED_PROJECT => archived_project(),
                PROJECT => project(),
                _ => {
                    let detail = ErrorDetail::NotFound {
                        entity: protocol::NotFoundEntity::PROJECT,
                    };
                    return reply(ServerBody::WireError(
                        WireError::new(&detail, "no such project", None).unwrap(),
                    ));
                }
            };
            if project.archived == Archived::No || unarchive.expected_revision != project.revision {
                return reply(crate::queue_script::precondition(
                    &PreconditionCurrent::Revision(project.revision),
                    "project revision is stale or it is not archived",
                ));
            }
            project.archived = Archived::No;
            project.revision += 1;
            reply(ServerBody::ProjectUpdated(ProjectUpdated {
                project,
                replayed: Replayed::No,
            }))
        }
        ClientBody::CreateSession(_) => reply(ServerBody::SessionUpdated(SessionUpdated {
            session: session(),
            replayed: Replayed::No,
        })),
        ClientBody::ListSessions(_) => reply(ServerBody::SessionPage(SessionPage {
            sessions: vec![session()],
            next: None,
        })),
        ClientBody::EnqueueTurn(turn) => {
            let digest = format!("{:?}{:?}", turn.session_id, turn.item);
            let commit = shared.commit(turn.idempotency_key, digest);
            if commit == Commit::Conflict {
                let detail = ErrorDetail::IdempotencyConflict {
                    original_kind: protocol::Kind::ENQUEUE_TURN,
                };
                return reply(ServerBody::WireError(
                    WireError::new(&detail, "idempotency key reused", None).unwrap(),
                ));
            }
            reply(ServerBody::Enqueued(Enqueued {
                item: item(),
                queue_change_seq: 1,
                replayed: if commit == Commit::Replay {
                    Replayed::Yes
                } else {
                    Replayed::No
                },
            }))
        }
        ClientBody::EnqueueExecute(execute) => {
            shared.workspace.lock().unwrap().push(execute.item.clone());
            let mut item = item();
            item.item_id = EXEC_ITEM;
            item.kind = ItemKind::EXECUTE;
            item.lane.kind = LaneKind::WORKSPACE;
            reply(ServerBody::Enqueued(Enqueued {
                item,
                queue_change_seq: 1,
                replayed: Replayed::No,
            }))
        }
        ClientBody::RespondApproval(respond) => {
            shared.responses.lock().unwrap().push(respond.clone());
            if respond.approval_id == LATE_APPROVAL {
                let current = PreconditionCurrent::ApprovalResolved {
                    outcome: ApprovalState::DENIED,
                    by: Some(WireActor::Device(WINNER)),
                }
                .to_open()
                .unwrap();
                let detail = ErrorDetail::PreconditionFailed { current };
                return reply(ServerBody::WireError(
                    WireError::new(&detail, "approval already resolved", None).unwrap(),
                ));
            }
            let outcome = match respond.decision {
                protocol::Decision::Approve => ApprovalOutcome::APPROVED,
                _ => ApprovalOutcome::DENIED,
            };
            reply(ServerBody::ApprovalResponded(ApprovalResponded {
                approval_id: respond.approval_id,
                outcome,
                by: WireActor::Device(DeviceId::from_static_pub(&peer)),
                resolved_seq: 7,
                replayed: Replayed::No,
            }))
        }
        ClientBody::ReadToolArgs(read) => {
            let all = long_args();
            let start = usize::try_from(read.offset).unwrap().min(all.len());
            let end = (start + usize::try_from(read.len).unwrap()).min(all.len());
            reply(ServerBody::ToolArgs(protocol::ToolArgs {
                of: read.of,
                digest: args_digest(&all),
                offset: read.offset,
                total_size: all.len() as u64,
                data: WireBytes::new(all.as_bytes()[start..end].to_vec()),
            }))
        }
        ClientBody::ReadBlob(read) => {
            let all = PROPOSED.as_bytes();
            let start = usize::try_from(read.offset).unwrap().min(all.len());
            let end = (start + usize::try_from(read.len).unwrap()).min(all.len());
            reply(ServerBody::BlobChunk(protocol::BlobChunk {
                digest: args_digest(PROPOSED),
                offset: read.offset,
                total_size: all.len() as u64,
                data: WireBytes::new(all[start..end].to_vec()),
                end: if end == all.len() {
                    protocol::End::Eof
                } else {
                    protocol::End::More
                },
            }))
        }
        ClientBody::ListApprovals(list) if shared.options.long_args => {
            let all = long_args();
            let mut approval = pending(shared, list.session_id.unwrap_or(SESSION));
            approval.args_preview = all.chars().take(20).collect();
            approval.args_size = all.len() as u64;
            approval.args_digest = args_digest(&all);
            approval.args = Some(protocol::BlobRefW {
                digest: args_digest(&all),
                size: all.len() as u64,
                media_type: String::from("application/json"),
            });
            reply(ServerBody::ApprovalList(ApprovalList {
                approvals: vec![approval],
                next: list.session_id.is_some().then_some(6),
            }))
        }
        ClientBody::ListApprovals(list) => {
            let session = list.session_id.unwrap_or(SESSION);
            let approval = match shared.options.write {
                Some(stored) => pending_write(shared, session, stored),
                None => pending(shared, session),
            };
            reply(ServerBody::ApprovalList(ApprovalList {
                approvals: vec![approval],
                next: None,
            }))
        }
        ClientBody::Stop(_) => reply(ServerBody::StopAccepted(StopAccepted {
            stop_item_id: STOP_ITEM,
            targets: vec![StopTargetW {
                item_id: ITEM,
                state: ItemStateW {
                    state: ItemState::STOPPING,
                    outcome: None,
                },
            }],
            replayed: Replayed::No,
        })),
        ClientBody::SubscribeSession(subscribe) if shared.options.live_tools => {
            crate::live_script::subscribe(shared.master_id(), corr, sub, subscribe)
        }
        ClientBody::SubscribeSession(subscribe) => {
            let mut events = chain(shared.master_id(), shared.options.outcome);
            let head = events.last().map_or(0, |event| event.seq);
            // A client warm-started from its cache resumes after its last event.
            events.retain(|event| event.seq > subscribe.from.after_seq);
            let end = if subscribe.follow == protocol::Follow::ReplayOnly {
                ServerBody::SubscriptionEnded(SubscriptionEnded {
                    reason: EndReason::REPLAY_COMPLETE,
                })
            } else {
                ServerBody::Live(Live { next: head + 1 })
            };
            let mut replies = vec![(
                corr,
                SubId(0),
                ServerBody::Subscribed(Subscribed {
                    head: SubHead::Session {
                        head_seq: head,
                        head_hash: None,
                        status: SessionStatus::IDLE,
                    },
                }),
            )];
            if !events.is_empty() {
                replies.push((
                    Corr(0),
                    sub,
                    ServerBody::SessionEvents(SessionEvents { events }),
                ));
            }
            replies.push((Corr(0), sub, end));
            replies
        }
        _ => crate::pairing_script::respond(shared, peer, corr, body)
            .or_else(|| crate::queue_script::respond(shared, corr, body))
            .or_else(|| crate::profiles_script::respond(shared, corr, body))
            .or_else(|| {
                let answer = crate::environments_script::respond(shared, body)
                    .or_else(|| crate::files_script::respond(body))?;
                Some(vec![(corr, SubId(0), answer)])
            })
            .unwrap_or_default(),
    }
}

pub(crate) fn project() -> ProjectInfo {
    ProjectInfo {
        project_id: PROJECT,
        name: String::from("hn-code"),
        repo_path: String::from("/srv/hn-code"),
        archived: Archived::No,
        created_by: WireActor::Master,
        created_at_ms: UnixMillis(1_000),
        revision: 1,
        ext: Vec::new(),
        environment: None,
    }
}

/// Arguments longer than one read.
pub(crate) fn long_args() -> String {
    format!("{{\"command\":\"echo {}\"}}", "é".repeat(700_000))
}

fn args_digest(text: &str) -> protocol::WireDigest {
    let digest = event_records::re_exports::BlobDigest::of(text.as_bytes());
    protocol::WireDigest::from_bytes(*digest.as_bytes())
}

/// The one approval this master lists.
/// The change the scripted write proposes; its last line tries to clear the terminal.
pub(crate) const PROPOSED: &str =
    "--- a/notes.md\n+++ b/notes.md\n@@ -1,2 +1,3 @@\n # Notes\n-Old aim\n+New aim\n+\x1b[2JMore\n";

/// A waiting write, with its stored diff or without one.
fn pending_write(shared: &Shared, session_id: SessionId, stored: bool) -> ApprovalSummaryW {
    let mut approval = pending(shared, session_id);
    approval.tool = String::from("write");
    approval.effects = vec![ToolEffect::WRITE_WORKSPACE];
    approval.args_preview = String::from("{\"path\":\"notes.md\"}");
    approval.proposed_diff = stored.then(|| protocol::DiffSummaryW {
        blob: protocol::BlobRefW {
            digest: args_digest(PROPOSED),
            size: PROPOSED.len() as u64,
            media_type: String::from("text/plain"),
        },
        files: vec![protocol::DiffFileW {
            path: String::from("notes.md"),
            change: protocol::FileChangeW::MODIFIED,
            insertions: 2,
            deletions: 1,
        }],
        files_total: 1,
        insertions: 2,
        deletions: 1,
    });
    approval
}

fn pending(shared: &Shared, session_id: SessionId) -> ApprovalSummaryW {
    let environment = shared
        .environment
        .lock()
        .unwrap()
        .state
        .as_ref()
        .and_then(|state| Some(state.active.as_ref()?.captured.identity));
    ApprovalSummaryW {
        session_id,
        approval_id: APPROVAL,
        turn_id: TURN,
        tool_call_id: ToolCallId::from_bytes([43; 16]),
        tool: String::from("run_command"),
        effects: vec![ToolEffect::RUN_PROCESS],
        args_preview: String::from("{\"command\":\"cargo test\"}"),
        args: None,
        args_digest: protocol::WireDigest::from_bytes([5; 32]),
        args_size: 24,
        environment,
        remember_scopes: Vec::new(),
        requested_seq: 6,
        requested_at_ms: UnixMillis(4_000),
        state: ApprovalState::PENDING,
        by: None,
        proposed_diff: None,
    }
}

fn archived_project() -> ProjectInfo {
    ProjectInfo {
        project_id: ARCHIVED_PROJECT,
        name: String::from("old"),
        archived: Archived::Yes,
        revision: 3,
        ..project()
    }
}

pub(crate) fn session() -> SessionSummary {
    SessionSummary {
        session_id: SESSION,
        project_id: PROJECT,
        title: String::from("first"),
        title_source: TitleSource::USER,
        status: SessionStatus::IDLE,
        flags: SessionFlags {
            archived: Archived::No,
            unavailable: Availability::Ok,
        },
        last_activity_ms: UnixMillis(2_000),
        head_seq: 6,
        queued: 0,
        pending_approvals: 0,
        oldest_approval: None,
        created_by: WireActor::Master,
        created_at_ms: UnixMillis(1_000),
        ext: Vec::new(),
    }
}

pub(crate) fn item() -> WorkItemSummary {
    WorkItemSummary {
        item_id: ITEM,
        lane: LaneW {
            kind: LaneKind::TURN,
            key: None,
        },
        kind: ItemKind::TURN,
        position: 1,
        state: ItemStateW {
            state: ItemState::QUEUED,
            outcome: None,
        },
        revision: 1,
        delivery: Some(protocol::Delivery::NextTurn),
        overrides: None,
        preview: String::from("hello"),
        turn_id: None,
        retry_of: None,
        target: None,
        submitted_by: WireActor::Master,
        submitted_at_ms: UnixMillis(3_000),
        last_edited_by: None,
        updated_at_ms: UnixMillis(3_000),
        ext: Vec::new(),
    }
}

/// A real hash chain: one turn of `ITEM` with a single text block.
fn chain(master: MasterId, outcome: event_records::TurnOutcome) -> Vec<WireEvent> {
    let bodies: Vec<EventBody> = vec![
        SessionCreated {
            master_id: master,
            project_id: PROJECT,
            mode: RecordMode::Agent,
            default_profile_id: None,
            ext: ExtList::empty(),
        }
        .into(),
        TurnStarted {
            turn_id: TURN,
            item_id: ITEM,
            parent_turn_id: None,
            supersedes_turn_id: None,
            origin: TurnOrigin::New,
            retry_of_item: None,
            profile_id: None,
            provider_kind: "openai".try_into().unwrap(),
            model: "gpt".try_into().unwrap(),
            mode: RecordMode::Agent,
            context_root_id: None,
            auto_hold: AutoHold::None,
            plan_id: None,
            ext: ExtList::empty(),
        }
        .into(),
        UserMessage {
            turn_id: TURN,
            message_id: MessageId::from_bytes([23; 16]),
            content: Content::Inline("hello".try_into().unwrap()),
            attachments: event_records::BoundedVec::default(),
            ext: ExtList::empty(),
        }
        .into(),
        BlockStarted {
            turn_id: TURN,
            block_id: BLOCK,
            round: 1,
            ordinal: 0,
            kind: BlockKind::Text,
            ext: ExtList::empty(),
        }
        .into(),
        BlockCompleted {
            turn_id: TURN,
            block_id: BLOCK,
            content: Content::Inline(REPLY.try_into().unwrap()),
            partial: false,
            ext: ExtList::empty(),
        }
        .into(),
        WorkspaceActionStarted {
            item_id: EXEC_ITEM,
            attempt_id: AttemptId::from_bytes([26; 16]),
            summary: "cargo test".try_into().unwrap(),
            ext: ExtList::empty(),
        }
        .into(),
        WorkspaceActionFinished {
            item_id: EXEC_ITEM,
            outcome: WorkspaceOutcome::Succeeded,
            failure_class: None,
            exit_code: Some(0),
            output: None,
            output_preview: EXEC_OUTPUT.try_into().unwrap(),
            duration_ms: 12,
            effects: None,
            ext: ExtList::empty(),
        }
        .into(),
        ModelCallCompleted {
            turn_id: TURN,
            round: 1,
            status: ModelCallStatus::Ok,
            finish_reason: None,
            error_class: None,
            usage: usage(),
            latency_ms: 6,
            first_event_ms: None,
            served_model: Some(SERVED_MODEL.try_into().unwrap()),
            served_provider: None,
            replay: None,
            intent_count: 0,
            ext: ExtList::empty(),
        }
        .into(),
        TurnFinished {
            turn_id: TURN,
            outcome,
            cut: (outcome == event_records::TurnOutcome::CutOff).then_some(
                event_records::ReplyCut::OutputLimit {
                    output_tokens: 8_192,
                    reasoning_tokens: 8_000,
                    limit: event_records::OutputLimit::Profile { tokens: 8_192 },
                },
            ),
            failure_class: None,
            message: None,
            provider_detail: None,
            stop_item_id: None,
            effects: None,
            interrupt_reason: None,
            cleanup_incomplete: false,
            rounds: 1,
            usage: usage(),
            active_ms: 7,
            wall_ms: 9,
            changes: None,
            ext: ExtList::empty(),
        }
        .into(),
    ];
    link_chain(bodies)
}

/// The scripted turn's usage: one round with reasoning, a cache read and a cost.
fn usage() -> Usage {
    Usage {
        input: 10,
        output: 5,
        reasoning: 3,
        cache_read: 2,
        cost: Some(PicoUsd::from_pico(COST_PICO)),
        ..Usage::default()
    }
}

/// Hash-links `bodies` into the scripted session's chain from genesis.
pub(crate) fn link_chain(bodies: Vec<EventBody>) -> Vec<WireEvent> {
    let mut link = ChainLink::genesis(SESSION);
    bodies
        .into_iter()
        .zip(1_u8..)
        .map(|(body, n)| {
            let meta = RecordMeta {
                event_id: EventId::from_bytes([n; 16]),
                occurred_at: Timestamp::UNIX_EPOCH,
                actor: Actor::Master,
            };
            let record =
                EncodedRecord::encode(EventRecord::new(link, meta, &body).unwrap()).unwrap();
            link = ChainLink::after(SESSION, record.record().seq(), record.hash()).unwrap();
            WireEvent {
                seq: record.record().seq().get(),
                hash: WireEventHash::from_bytes(record.hash().into_bytes()),
                record: WireBytes::new(record.as_bytes().to_vec()),
            }
        })
        .collect()
}
