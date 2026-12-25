//! One maximal master-to-client body per kind.
use crate::prelude::*;
use crate::re_exports::*;
use crate::*;

use crate::test_support::samples::*;

const ID: [u8; 16] = [0xFF; 16];

fn hash() -> WireEventHash {
    WireEventHash::from_bytes([0xFF; 32])
}

fn dig() -> WireDigest {
    WireDigest::from_bytes([0xFF; 32])
}

fn up() -> UploadId {
    UploadId::from_bytes(ID)
}

pub fn wire_error() -> WireError {
    WireError::new(
        &ErrorDetail::PreconditionFailed {
            current: PreconditionCurrent::ItemState(item_state())
                .to_open()
                .expect("precondition encodes"),
        },
        s(MAX_ERROR_MESSAGE),
        Some(u32::MAX),
    )
    .expect("error encodes")
}

fn event() -> WireEvent {
    WireEvent {
        seq: u64::MAX,
        hash: hash(),
        record: WireBytes::new(vec![0xFF; MAX_EVENT_BYTES]),
    }
}

fn context_usage() -> ContextUsageW {
    ContextUsageW {
        window: UsageWindowW::Known {
            tokens: u64::MAX,
            source: WindowSourceCode::new(u16::MAX),
            used_percent: u16::MAX,
            summary_percent: u16::MAX,
        },
        used: u64::MAX,
        basis: TokenBasisCode::new(u16::MAX),
        input_limit: u64::MAX,
        reply_reserve: u64::MAX,
        summary_reserve: u64::MAX,
        hold: SummaryHoldW::Until(u64::MAX),
        summary_at: u64::MAX,
        until_summary: u64::MAX,
        level: UsageLevelCode::new(u16::MAX),
        cached: Some(u64::MAX),
        parts: UsagePartsW {
            instructions: u64::MAX,
            root: u64::MAX,
            conversation: u64::MAX,
            latest_results: u64::MAX,
        },
        head_seq: u64::MAX,
        leaf_turn_id: Some(TurnId::from_bytes(ID)),
        context_root_id: Some(ContextRootId::from_bytes(ID)),
        profile_id: ProfileId::from_bytes(ID),
        model: s(128),
    }
}

pub fn server_bodies() -> Vec<ServerBody> {
    let master = MasterId::from_bytes([0xFF; 32]);
    let device_id = DeviceId::from_bytes([0xFF; 32]);
    vec![
        welcome().into(),
        reject().into(),
        Pong {
            nonce: u64::MAX,
            server_time_ms: ms(),
        }
        .into(),
        Goodbye {
            reason: GoodbyeReason::new(u16::MAX),
            message: s(256),
            retry_after_ms: Some(u32::MAX),
        }
        .into(),
        MasterInfo {
            master_id: master,
            name: s(MAX_NAME),
            provider_kinds: vec![ProviderKindW {
                kind: ProviderKindCode::new(u16::MAX),
                label: s(MAX_NAME),
            }],
            modes: vec![Mode::new(u16::MAX); 16],
            tools: vec![ToolInfoW {
                name: s(MAX_NAME),
                effects: vec![ToolEffect::new(u16::MAX); 8],
                description: s(512),
            }],
            caps: MasterCaps {
                max_executing_sessions: u16::MAX,
                max_processes: u16::MAX,
            },
            ext: ext(),
        }
        .into(),
        wire_error().into(),
        Paired {
            master_id: master,
            device_id,
            device_name: s(MAX_NAME),
            capabilities: vec![Capability::new(s(32)); 32],
            limits: valid_limits(),
        }
        .into(),
        InviteCreated {
            invite_id: InviteId::from_bytes(ID),
            code: PairingCode::from_bytes(ID),
            master_id: master,
            master_static_pub: StaticPub::from_bytes([0xFF; 32]),
            endpoints: vec![s(256); 8],
            expires_at_ms: ms(),
            uri: InviteUri::new(s(MAX_INVITE_URI)),
        }
        .into(),
        InviteList {
            invites: vec![
                InviteInfoW {
                    invite_id: InviteId::from_bytes(ID),
                    label: s(MAX_NAME),
                    created_by: actor(),
                    expires_at_ms: ms(),
                    used_at_ms: Some(ms()),
                    used_by: Some(device_id),
                    attempts_left: u8::MAX,
                };
                64
            ],
        }
        .into(),
        InviteRevoked {
            invite_id: InviteId::from_bytes(ID),
            replayed: Replayed::Yes,
        }
        .into(),
        DeviceList {
            devices: vec![device()],
        }
        .into(),
        DeviceUpdated {
            device: device(),
            replayed: Replayed::Yes,
        }
        .into(),
        project_environment().into(),
        environment_source().into(),
        ProjectList {
            projects: vec![project()],
        }
        .into(),
        ProjectUpdated {
            project: project(),
            replayed: Replayed::Yes,
        }
        .into(),
        SessionUpdated {
            session: summary(),
            replayed: Replayed::Yes,
        }
        .into(),
        SessionDeleted {
            session_id: SessionId::from_bytes(ID),
            replayed: Replayed::Yes,
        }
        .into(),
        SessionPage {
            sessions: vec![summary()],
            next: Some(PageToken::new(WireBytes::new(vec![0xFF; MAX_PAGE_TOKEN]))),
        }
        .into(),
        SessionDetail {
            session: summary(),
            head_hash: Some(hash()),
            active_leaf: Some(TurnId::from_bytes(ID)),
            policy: policy(),
            context: Some(context_usage()),
            scratch_root: Some(s(MAX_PATH)),
        }
        .into(),
        SessionPolicyInfo { policy: policy() }.into(),
        SessionDefaultsInfo {
            defaults: defaults(),
        }
        .into(),
        ProfileList {
            profiles: vec![profile()],
            title_profile: Some(ProfileId::from_bytes(ID)),
            servers: vec![server()],
        }
        .into(),
        ModelServerInfo { server: server() }.into(),
        ProfileUpdated {
            profile: profile(),
            replayed: Replayed::Yes,
        }
        .into(),
        ProfileRemoved {
            profile_id: ProfileId::from_bytes(ID),
            replayed: Replayed::Yes,
        }
        .into(),
        model_page().into(),
        local_models().into(),
        probed_local_models().into(),
        Enqueued {
            item: work_item(),
            queue_change_seq: u64::MAX,
            replayed: Replayed::Yes,
        }
        .into(),
        QueueItemEdited {
            item: work_item(),
            queue_change_seq: u64::MAX,
            replayed: Replayed::Yes,
        }
        .into(),
        StopAccepted {
            stop_item_id: ItemId::from_bytes(ID),
            targets: vec![StopTargetW {
                item_id: ItemId::from_bytes(ID),
                state: item_state(),
            }],
            replayed: Replayed::Yes,
        }
        .into(),
        QueuePage {
            items: vec![work_item()],
            queue_change_seq: u64::MAX,
            page: Page::More,
        }
        .into(),
        WorkItemDetail {
            item: WorkItemSummary {
                kind: ItemKind::EXECUTE,
                ..work_item()
            },
            payload: WorkItemPayload::Execute(ExecuteItem {
                argv: vec![s(MAX_PATH)],
                cwd: s(MAX_PATH),
                timeout_s: 1_800,
            })
            .to_open()
            .expect("payload encodes"),
            attempts: vec![
                AttemptW {
                    attempt: u16::MAX,
                    started_at_ms: ms(),
                    finished_at_ms: Some(ms()),
                    state: AttemptState::new(u16::MAX),
                };
                32
            ],
            linked: vec![ItemId::from_bytes(ID); 32],
        }
        .into(),
        ApprovalResponded {
            approval_id: ApprovalId::from_bytes(ID),
            outcome: ApprovalOutcome::new(u16::MAX),
            by: actor(),
            resolved_seq: u64::MAX,
            replayed: Replayed::Yes,
        }
        .into(),
        PlanResponded {
            plan_id: PlanId::from_bytes(ID),
            decision: PlanDecisionW::Accepted {
                start: PlanStart::new(u16::MAX),
                item_id: ItemId::from_bytes(ID),
            },
            replayed: Replayed::Yes,
        }
        .into(),
        SummaryChoiceResponded {
            choice_id: SummaryChoiceId::from_bytes(ID),
            writer: SummaryWriterCode::new(u16::MAX),
            replayed: Replayed::Yes,
        }
        .into(),
        summary_choice_info().into(),
        ApprovalList {
            approvals: vec![ApprovalSummaryW {
                session_id: SessionId::from_bytes(ID),
                approval_id: ApprovalId::from_bytes(ID),
                turn_id: TurnId::from_bytes(ID),
                tool_call_id: ToolCallId::from_bytes(ID),
                tool: s(MAX_NAME),
                effects: vec![ToolEffect::new(u16::MAX); 8],
                args_preview: s(MAX_PREVIEW),
                args: Some(blob_ref()),
                args_digest: dig(),
                args_size: u64::MAX,
                environment: Some(dig()),
                remember_scopes: vec![rule_spec(); 3],
                requested_seq: u64::MAX,
                requested_at_ms: ms(),
                state: ApprovalState::new(u16::MAX),
                by: Some(actor()),
                proposed_diff: Some(DiffSummaryW {
                    blob: blob_ref(),
                    files: vec![
                        DiffFileW {
                            path: s(256),
                            change: FileChangeW::new(u16::MAX),
                            insertions: u32::MAX,
                            deletions: u32::MAX,
                        };
                        32
                    ],
                    files_total: u32::MAX,
                    insertions: u32::MAX,
                    deletions: u32::MAX,
                }),
            }],
            next: Some(u64::MAX),
        }
        .into(),
        ToolArgs {
            of: ToolArgsOf::Call(ToolCallId::from_bytes(ID)),
            digest: dig(),
            total_size: u64::MAX,
            offset: u64::MAX - MAX_BLOB_CHUNK_POSTCARD as u64,
            data: WireBytes::new(vec![0xff; MAX_BLOB_CHUNK_POSTCARD]),
        }
        .into(),
        ChildrenPage {
            head_seq: u64::MAX,
            head_hash: hash(),
            total: u32::MAX,
            rows: vec![script_row(ToolOriginW::Script {
                parent: ToolCallId::from_bytes(ID),
                ordinal: u32::MAX - 2,
                line_hint: Some(u32::MAX),
            })],
            next: Some(ChildCursorW {
                session_id: SessionId::from_bytes(ID),
                parent: ToolCallId::from_bytes(ID),
                high_water: u32::MAX,
                next_ordinal: u32::MAX - 1,
            }),
        }
        .into(),
        ScriptsPage {
            head_seq: u64::MAX,
            head_hash: hash(),
            total: u32::MAX,
            rows: vec![script_row(ToolOriginW::Model {
                provider_call_id: s(128),
                ordinal: u32::MAX,
            })],
            next: Some(ScriptCursorW {
                session_id: SessionId::from_bytes(ID),
                turn: TurnId::from_bytes(ID),
                high_water: u64::MAX,
                after: Some(u64::MAX - 1),
            }),
        }
        .into(),
        OpenScriptPage {
            open: Some(Box::new(open_script())),
        }
        .into(),
        Subscribed {
            head: SubHead::Session {
                head_seq: u64::MAX,
                head_hash: Some(hash()),
                status: SessionStatus::new(u16::MAX),
            },
        }
        .into(),
        Unsubscribed {
            target_sub: SubId(u32::MAX),
        }
        .into(),
        SessionEvents {
            events: vec![event()],
        }
        .into(),
        Live { next: u64::MAX }.into(),
        SessionListSnapshotPage {
            page: Page::More,
            projects: vec![project()],
            sessions: vec![summary()],
            cursor: FeedCursor { seq: u64::MAX },
        }
        .into(),
        SessionListChanges {
            changes: vec![CatalogChangeEntry {
                seq: u64::MAX,
                change: CatalogChange::ProjectUpsert(project()),
            }],
        }
        .into(),
        QueueSnapshotPage {
            page: Page::More,
            items: vec![work_item()],
            cursor: QueueCursor {
                change_seq: u64::MAX,
            },
        }
        .into(),
        QueueChanges {
            changes: vec![QueueChangeEntry {
                change_seq: u64::MAX,
                change: QueueChange::Upsert(work_item()),
            }],
        }
        .into(),
        AttentionSnapshotPage {
            page: Page::More,
            entries: vec![attention()],
            cursor: AttentionCursor { seq: u64::MAX },
        }
        .into(),
        AttentionChanges {
            entries: vec![attention()],
        }
        .into(),
        SessionStatusPush {
            oldest_approval: Some(ApprovalId::from_bytes(ID)),
            waiting_plan: Some(PlanId::from_bytes(ID)),
            open_choice: Some(SummaryChoiceId::from_bytes(ID)),
            pending_approvals: u32::MAX,
            status: SessionStatus::new(u16::MAX),
            flags: SessionFlags {
                archived: Archived::Yes,
                unavailable: Availability::Unavailable,
            },
            head_seq: u64::MAX,
        }
        .into(),
        ContextUsagePush {
            usage: context_usage(),
        }
        .into(),
        SubscriptionReset {
            reason: ResetReason::new(u16::MAX),
            resume_from: u64::MAX,
        }
        .into(),
        SubscriptionEnded {
            reason: EndReason::new(u16::MAX),
        }
        .into(),
        BlockSnapshot {
            turn_id: TurnId::from_bytes(ID),
            block_id: BlockId::from_bytes(ID),
            block_kind: BlockKind::new(u16::MAX),
            upto_delta_seq: u32::MAX,
            omitted_prefix_bytes: u64::MAX,
            text: s(MAX_SNAPSHOT_TEXT),
        }
        .into(),
        BlockDelta {
            block_id: BlockId::from_bytes(ID),
            delta_seq: u32::MAX,
            text: s(MAX_DELTA),
        }
        .into(),
        ToolArgsDelta {
            tool_call_id: ToolCallId::from_bytes(ID),
            delta_seq: u32::MAX,
            json_text: s(MAX_DELTA),
        }
        .into(),
        ToolOutputDelta {
            tool_call_id: ToolCallId::from_bytes(ID),
            stream: OutputStream::new(u16::MAX),
            offset: u64::MAX,
            data: WireBytes::new(vec![0xFF; MAX_DELTA]),
        }
        .into(),
        TurnProgress {
            turn_id: TurnId::from_bytes(ID),
            phase: TurnPhase::QUEUED_FOR_MODEL,
            round: u16::MAX,
            ahead: Some(u32::MAX),
        }
        .into(),
        DeltaGap {
            target: GapTarget::ToolArgs(ToolCallId::from_bytes(ID)),
        }
        .into(),
        SummaryProgress {
            summary_id: SummaryId::from_bytes(ID),
            phase: TurnPhase::QUEUED_FOR_MODEL,
            ahead: Some(u32::MAX),
        }
        .into(),
        BlobChunk {
            digest: dig(),
            offset: u64::MAX,
            total_size: u64::MAX,
            data: WireBytes::new(vec![0xFF; MAX_BLOB_CHUNK_POSTCARD]),
            end: End::Eof,
        }
        .into(),
        PutBlobReady {
            upload_id: up(),
            received: u64::MAX,
            already_present: Present::Yes,
        }
        .into(),
        PutBlobAck {
            upload_id: up(),
            received: u64::MAX,
        }
        .into(),
        BlobStored { blob: blob_ref() }.into(),
        PutBlobAborted { upload_id: up() }.into(),
        ScratchPage {
            entries: vec![ScratchEntryW {
                name: s(MAX_SCRATCH_NAME),
                form: ScratchNameW::Unusable,
                kind: ScratchKind::OTHER,
                is_link: true,
                size: u64::MAX,
                modified_ms: Some(UnixMillis(i64::MIN)),
            }],
            next: Some(WireBytes::new(vec![0xFF; MAX_SCRATCH_NAME])),
        }
        .into(),
        ScratchChunk {
            offset: u64::MAX,
            total_size: u64::MAX,
            stamp: dig(),
            data: WireBytes::new(vec![0xFF; MAX_BLOB_CHUNK_POSTCARD]),
            end: End::Eof,
        }
        .into(),
    ]
}

fn open_script() -> OpenScriptW {
    let open = |origin, requested_seq| ScriptCallW {
        status: None,
        exit_code: None,
        child_digest: None,
        requested_seq,
        ..script_row(origin)
    };
    OpenScriptW {
        head_seq: u64::MAX,
        head_hash: hash(),
        script: open(
            ToolOriginW::Model {
                provider_call_id: s(128),
                ordinal: u32::MAX,
            },
            u64::MAX - 1,
        ),
        total: u32::MAX,
        rows: vec![open(
            ToolOriginW::Script {
                parent: ToolCallId::from_bytes(ID),
                ordinal: u32::MAX,
                line_hint: Some(u32::MAX),
            },
            u64::MAX,
        )],
    }
}

fn script_row(origin: ToolOriginW) -> ScriptCallW {
    let model = matches!(origin, ToolOriginW::Model { .. });
    let mut groups = [ChildGroupCountsW::default(); 6];
    if let Some(other) = groups.last_mut() {
        *other = ChildGroupCountsW {
            admitted: u32::MAX,
            started: u32::MAX,
            statuses: [0, u32::MAX, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            nonzero_exit: u32::MAX,
        };
    }
    ScriptCallW {
        call_id: ToolCallId::from_bytes(ID),
        turn_id: TurnId::from_bytes(ID),
        round: u32::MAX,
        origin,
        tool: if model {
            "run_script".into()
        } else {
            s(MAX_NAME)
        },
        subject: ToolSubjectW::Paths {
            paths: vec![s(512); 4],
            omitted: u32::MAX,
        },
        args_digest: dig(),
        args_size: u64::MAX,
        args_preview: s(MAX_PREVIEW),
        args: Some(blob_ref()),
        started: true,
        status: Some(ToolStatusW::ERROR),
        exit_code: Some(i32::MIN),
        duration_ms: Some(u64::MAX),
        partial_effects: Effects::POSSIBLE,
        capture: Some(CaptureW {
            state: CaptureStateW::Incomplete,
            retained_start: 0,
            retained_bytes: 4096,
            total_bytes: Some(u64::MAX),
            loss: Some(CaptureLossW::Interrupted),
            inline: Some(s(4096)),
        }),
        output: Some(blob_ref()),
        diff: Some(blob_ref()),
        summary: Some(s(4096)),
        child_digest: model.then(|| ChildDigestW {
            total: u32::MAX,
            started: u32::MAX,
            statuses: [0, u32::MAX, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            peak_open: u32::MAX,
            undelivered: u32::MAX,
            unconsumed_reads: u32::MAX,
            unreleased_effects: u32::MAX,
            world_changing_started: true,
            partial_effects: Effects::POSSIBLE,
            groups,
            notable: vec![
                NotableChildW {
                    id: ToolCallId::from_bytes(ID),
                    ordinal: u32::MAX - 1,
                    group: ChildGroupW::Other,
                    status: ToolStatusW::ERROR,
                    exit_code: Some(i32::MIN),
                    partial_effects: Effects::POSSIBLE
                };
                4
            ],
            notable_omitted: u32::MAX - 4,
            nonzero_exit: u32::MAX,
            unreleased_first_names: vec![s(MAX_NAME); 4],
            files: FileCountsW {
                files_read: u64::MAX,
                bytes_read: u64::MAX,
                listings: u64::MAX,
                scratch_writes: u64::MAX,
                scratch_bytes: u64::MAX,
            },
        }),
        requested_seq: u64::MAX - 1,
    }
}

/// An open question at its largest.
pub(super) fn summary_choice_info() -> SummaryChoiceInfo {
    let model = || ChoiceModelW {
        profile_id: ProfileId::from_bytes(ID),
        provider_kind: s(MAX_NAME),
        model: s(128),
    };
    let outlook = || WriterOutlookW::Ready {
        server: address(),
        forecast: SummaryForecastW {
            method: SummaryMethodCode::new(u16::MAX),
            requests: u16::MAX,
            input_tokens: u64::MAX,
            output_tokens: u64::MAX,
            cost: SummaryCostW::UpTo(u64::MAX),
        },
    };
    SummaryChoiceInfo {
        choice_id: SummaryChoiceId::from_bytes(ID),
        item_id: ItemId::from_bytes(ID),
        leaf_turn_id: TurnId::from_bytes(ID),
        old: model(),
        new: model(),
        conversation_tokens: u64::MAX,
        limit_tokens: u64::MAX,
        evidence: ChoiceEvidenceCode::new(u16::MAX),
        state: SummaryChoiceStateW::Open {
            work: ChoiceWorkCode::new(u16::MAX),
            old: outlook(),
            new: outlook(),
        },
    }
}
