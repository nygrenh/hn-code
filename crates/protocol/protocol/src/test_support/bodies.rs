//! One maximal body per kind, by direction.
use crate::prelude::*;
use crate::re_exports::*;
use crate::*;

use crate::test_support::samples::*;

const ID: [u8; 16] = [0xFF; 16];

fn sid() -> SessionId {
    SessionId::from_bytes(ID)
}

fn key() -> IdempotencyKey {
    IdempotencyKey::from_bytes(ID)
}

fn iid() -> ItemId {
    ItemId::from_bytes(ID)
}

fn tid() -> TurnId {
    TurnId::from_bytes(ID)
}

fn pid() -> ProjectId {
    ProjectId::from_bytes(ID)
}

fn prof() -> ProfileId {
    ProfileId::from_bytes(ID)
}

fn up() -> UploadId {
    UploadId::from_bytes(ID)
}

fn dig() -> WireDigest {
    WireDigest::from_bytes([0xFF; 32])
}

fn hash() -> WireEventHash {
    WireEventHash::from_bytes([0xFF; 32])
}

fn dev() -> DeviceId {
    DeviceId::from_bytes([0xFF; 32])
}

fn turn_item() -> TurnItem {
    TurnItem {
        content: content(),
        attachments: attachments(),
        overrides: overrides(),
        delivery: Delivery::Steer,
    }
}

pub fn client_bodies() -> Vec<ClientBody> {
    vec![
        hello().into(),
        Ping { nonce: u64::MAX }.into(),
        Goodbye {
            reason: GoodbyeReason::new(u16::MAX),
            message: s(256),
            retry_after_ms: Some(u32::MAX),
        }
        .into(),
        CancelRequest {
            target: Corr(u32::MAX),
        }
        .into(),
        GetMasterInfo {}.into(),
        Pair {
            invite_id: InviteId::from_bytes(ID),
            code: PairingCode::from_bytes(ID),
            device_name: s(MAX_NAME),
            device_kind: DeviceKind::new(u16::MAX),
        }
        .into(),
        CreateInvite {
            label: s(MAX_NAME),
            ttl_s: MAX_INVITE_TTL_S,
            idempotency_key: key(),
        }
        .into(),
        ListInvites {}.into(),
        RevokeInvite {
            invite_id: InviteId::from_bytes(ID),
            idempotency_key: key(),
        }
        .into(),
        ListDevices {}.into(),
        RenameDevice {
            device_id: dev(),
            name: s(MAX_NAME),
            idempotency_key: key(),
        }
        .into(),
        RevokeDevice {
            device_id: dev(),
            idempotency_key: key(),
        }
        .into(),
        GetProjectEnvironment { project_id: pid() }.into(),
        ConfigureEnvironment {
            project_id: pid(),
            expected_revision: Some(u32::MAX),
            shell: s(MAX_NAME),
            inputs: environment_texts(MAX_ENVIRONMENT_INPUTS),
        }
        .into(),
        InspectEnvironment { project_id: pid() }.into(),
        CaptureEnvironment {
            project_id: pid(),
            source: dig(),
        }
        .into(),
        CancelEnvironmentCapture { project_id: pid() }.into(),
        ActivateEnvironment {
            project_id: pid(),
            identity: dig(),
            stale: StaleSource::Accept,
        }
        .into(),
        ClearEnvironment {
            project_id: pid(),
            expected_revision: u32::MAX,
        }
        .into(),
        ListProjects {
            include_archived: Archived::Yes,
        }
        .into(),
        RegisterProject {
            name: s(MAX_PROJECT_NAME),
            repo_path: s(MAX_PATH),
            idempotency_key: key(),
        }
        .into(),
        UpdateProject {
            project_id: pid(),
            expected_revision: u32::MAX,
            name: Some(s(MAX_PROJECT_NAME)),
            idempotency_key: key(),
        }
        .into(),
        ArchiveProject {
            project_id: pid(),
            idempotency_key: key(),
        }
        .into(),
        UnarchiveProject {
            project_id: pid(),
            expected_revision: u32::MAX,
            idempotency_key: key(),
        }
        .into(),
        CreateSession {
            project_id: pid(),
            title: Some(s(MAX_TITLE)),
            policy: Some(SessionPolicySpec {
                mode: Some(Mode::new(u16::MAX)),
                default_profile: Some(prof()),
            }),
            idempotency_key: key(),
        }
        .into(),
        RenameSession {
            session_id: sid(),
            title: s(MAX_TITLE),
            idempotency_key: key(),
        }
        .into(),
        ArchiveSession {
            session_id: sid(),
            idempotency_key: key(),
        }
        .into(),
        UnarchiveSession {
            session_id: sid(),
            idempotency_key: key(),
        }
        .into(),
        DeleteSession {
            session_id: sid(),
            idempotency_key: key(),
        }
        .into(),
        ListSessions {
            project_id: Some(pid()),
            include_archived: Archived::Yes,
            after: Some(PageToken::new(WireBytes::new(vec![0xFF; MAX_PAGE_TOKEN]))),
            limit: 200,
        }
        .into(),
        SearchSessions {
            query: s(MAX_TITLE),
            project_id: Some(pid()),
            include_archived: Archived::Yes,
            limit: 100,
        }
        .into(),
        GetSession { session_id: sid() }.into(),
        ReopenSession { session_id: sid() }.into(),
        GetSessionPolicy { session_id: sid() }.into(),
        GetSessionDefaults {}.into(),
        SetSessionDefaults {
            defaults: defaults(),
        }
        .into(),
        ListProfiles {}.into(),
        AddProfile {
            name: s(MAX_NAME),
            provider_kind: ProviderKindCode::OPENROUTER,
            model: s(128),
            base_url: Some(s(512)),
            params: params(),
            openrouter: Some(openrouter()),
            secret: Some(WriteOnlySecret::new(vec![0xFF; MAX_SECRET])),
            idempotency_key: key(),
        }
        .into(),
        UpdateProfile {
            profile_id: prof(),
            expected_revision: u32::MAX,
            name: Some(s(MAX_NAME)),
            model: Some(s(128)),
            base_url: BaseUrlChoice::Set(s(512)),
            params: Some(params()),
            openrouter: Some(openrouter()),
            idempotency_key: key(),
        }
        .into(),
        SetProfileSecret {
            profile_id: prof(),
            secret: WriteOnlySecret::new(vec![0xFF; MAX_SECRET]),
            idempotency_key: key(),
        }
        .into(),
        RemoveProfile {
            profile_id: prof(),
            idempotency_key: key(),
        }
        .into(),
        ListModels {
            provider_kind: ProviderKindCode::new(u16::MAX),
            query: Some(s(MAX_MODEL_QUERY)),
            require: vec![ModelParamCode::new(u16::MAX); MAX_REQUIRED_PARAMS],
            refresh: RefreshCatalog::new(u16::MAX),
            after: Some(PageToken::new(WireBytes::new(vec![0xFF; MAX_PAGE_TOKEN]))),
            limit: MAX_MODEL_PAGE,
        }
        .into(),
        ListLocalModels { profile_id: prof() }.into(),
        ProbeLocalModels {
            base_url: s(512),
            secret: Some(WriteOnlySecret::new(vec![0xFF; MAX_SECRET])),
        }
        .into(),
        SetModelServer { server: server() }.into(),
        EnqueueTurn {
            session_id: sid(),
            idempotency_key: key(),
            item: turn_item(),
        }
        .into(),
        EnqueueRegenerate {
            session_id: sid(),
            idempotency_key: key(),
            item: RegenerateItem {
                turn_id: tid(),
                overrides: overrides(),
            },
        }
        .into(),
        EnqueueEditAndResend {
            session_id: sid(),
            idempotency_key: key(),
            item: EditAndResendItem {
                turn_id: tid(),
                content: content(),
                attachments: attachments(),
                overrides: overrides(),
            },
        }
        .into(),
        EnqueueRetry {
            session_id: sid(),
            idempotency_key: key(),
            item_id: iid(),
            overrides: Some(overrides()),
        }
        .into(),
        EnqueueSetActiveBranch {
            session_id: sid(),
            idempotency_key: key(),
            item: SetActiveBranchItem {
                leaf_turn_id: tid(),
            },
        }
        .into(),
        EnqueueSummarise {
            session_id: sid(),
            idempotency_key: key(),
            item: SummariseItem {
                focus: Some(s(2_048)),
            },
        }
        .into(),
        EnqueueSelectContextRoot {
            session_id: sid(),
            idempotency_key: key(),
            item: SelectContextRootItem {
                turn_id: tid(),
                context_root_id: Some(ContextRootId::from_bytes(ID)),
            },
        }
        .into(),
        EnqueueSetPolicy {
            session_id: sid(),
            idempotency_key: key(),
            item: SetPolicyItem {
                mode: Some(Mode::new(u16::MAX)),
                default_profile: ProfileChoice::Set(prof()),
                add_rules: vec![rule_spec(); 16],
                remove_rules: vec![RuleId::from_bytes([0xFF; 16]); 16],
                approval_timeout: TimeoutChoice::Set(MAX_APPROVAL_TIMEOUT_S),
            },
        }
        .into(),
        EnqueueExecute {
            session_id: sid(),
            idempotency_key: key(),
            item: ExecuteItem {
                argv: vec![s(MAX_PATH)],
                cwd: s(MAX_PATH),
                timeout_s: 1_800,
            },
        }
        .into(),
        EnqueueGenerateTitle {
            session_id: sid(),
            idempotency_key: key(),
        }
        .into(),
        MoveQueueItem {
            session_id: sid(),
            idempotency_key: key(),
            item_id: iid(),
            expected_revision: u32::MAX,
            to: MoveTo::After(iid()),
        }
        .into(),
        ReplaceQueueItem {
            session_id: sid(),
            idempotency_key: key(),
            item_id: iid(),
            expected_revision: u32::MAX,
            content: content(),
            attachments: attachments(),
        }
        .into(),
        SetQueueItemOptions {
            session_id: sid(),
            idempotency_key: key(),
            item_id: iid(),
            expected_revision: u32::MAX,
            delivery: Some(Delivery::Steer),
            overrides: Some(overrides()),
        }
        .into(),
        CancelQueueItem {
            session_id: sid(),
            idempotency_key: key(),
            item_id: iid(),
            expected_revision: Some(u32::MAX),
        }
        .into(),
        Stop {
            session_id: sid(),
            idempotency_key: key(),
            scope: StopScope::Item(iid()),
        }
        .into(),
        ListQueue {
            session_id: sid(),
            include_terminal: MAX_INCLUDE_TERMINAL,
        }
        .into(),
        GetWorkItem {
            session_id: sid(),
            item_id: iid(),
        }
        .into(),
        RespondApproval {
            session_id: sid(),
            approval_id: ApprovalId::from_bytes(ID),
            decision: Decision::Deny { reason: s(1_024) },
            remember: Some(rule_spec()),
            idempotency_key: key(),
        }
        .into(),
        RespondPlan {
            session_id: sid(),
            plan_id: PlanId::from_bytes(ID),
            expected_leaf: TurnId::from_bytes(ID),
            answer: PlanAnswerW::Accept {
                start: PlanStart::new(u16::MAX),
                note: Some(s(24_576)),
            },
            idempotency_key: key(),
        }
        .into(),
        RespondSummaryChoice {
            session_id: sid(),
            choice_id: SummaryChoiceId::from_bytes(ID),
            writer: SummaryWriterCode::new(u16::MAX),
            idempotency_key: key(),
        }
        .into(),
        ReadSummaryChoice {
            session_id: sid(),
            choice_id: SummaryChoiceId::from_bytes(ID),
        }
        .into(),
        ListApprovals {
            session_id: Some(sid()),
            state: ApprovalFilter::Recent,
            before: Some(u64::MAX),
            limit: 64,
        }
        .into(),
        ReadToolArgs {
            session_id: sid(),
            of: ToolArgsOf::Approval(ApprovalId::from_bytes(ID)),
            offset: u64::MAX - u64::from(MAX_BLOB_CHUNK_POSTCARD as u32),
            len: MAX_BLOB_CHUNK_POSTCARD as u32,
        }
        .into(),
        ReadChildren {
            session_id: sid(),
            parent: ToolCallId::from_bytes(ID),
            cursor: Some(ChildCursorW {
                session_id: sid(),
                parent: ToolCallId::from_bytes(ID),
                high_water: u32::MAX,
                next_ordinal: u32::MAX - 1,
            }),
            byte_limit: MAX_SCRIPT_PAGE_BYTES,
        }
        .into(),
        ReadScripts {
            session_id: sid(),
            turn: TurnId::from_bytes(ID),
            cursor: Some(ScriptCursorW {
                session_id: sid(),
                turn: TurnId::from_bytes(ID),
                high_water: u64::MAX,
                after: Some(u64::MAX - 1),
            }),
            byte_limit: MAX_SCRIPT_PAGE_BYTES,
        }
        .into(),
        ReadOpenScript {
            session_id: sid(),
            byte_limit: MAX_SCRIPT_PAGE_BYTES,
        }
        .into(),
        SubscribeSessionList {
            from: Some(FeedCursor { seq: u64::MAX }),
            project_id: Some(pid()),
            include_archived: Archived::Yes,
        }
        .into(),
        SubscribeSession {
            session_id: sid(),
            from: EventCursor {
                after_seq: u64::MAX,
                after_hash: Some(hash()),
            },
            deltas: DeltaMode::OnWithToolArgs,
            follow: Follow::ReplayOnly,
        }
        .into(),
        SubscribeQueue {
            session_id: sid(),
            from: Some(QueueCursor {
                change_seq: u64::MAX,
            }),
            include_terminal: MAX_INCLUDE_TERMINAL,
        }
        .into(),
        SubscribeAttention {
            from: Some(AttentionCursor { seq: u64::MAX }),
        }
        .into(),
        Unsubscribe {
            target_sub: SubId(u32::MAX),
        }
        .into(),
        ReadBlob {
            session_id: sid(),
            digest: dig(),
            offset: u64::MAX,
            len: MAX_BLOB_CHUNK_POSTCARD as u32,
        }
        .into(),
        PutBlobBegin {
            session_id: sid(),
            size: MAX_UPLOAD,
            digest: dig(),
            media_type: s(MAX_MEDIA_TYPE),
            name: Some(s(MAX_FILE_NAME)),
            idempotency_key: key(),
        }
        .into(),
        PutBlobChunk {
            upload_id: up(),
            offset: u64::MAX,
            data: WireBytes::new(vec![0xFF; MAX_BLOB_CHUNK_POSTCARD]),
        }
        .into(),
        PutBlobFinish { upload_id: up() }.into(),
        PutBlobAbort { upload_id: up() }.into(),
        ListScratch {
            session_id: sid(),
            path: s(MAX_PATH),
            after: Some(WireBytes::new(vec![0xFF; MAX_SCRATCH_NAME])),
            limit: MAX_SCRATCH_ENTRIES as u16,
        }
        .into(),
        ReadScratch {
            session_id: sid(),
            path: s(MAX_PATH),
            offset: u64::MAX,
            len: MAX_BLOB_CHUNK_POSTCARD as u32,
            stamp: Some(dig()),
        }
        .into(),
    ]
}
