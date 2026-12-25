//! `Validate` negatives: one past each bound fails with the field named.
use hn_code_protocol::re_exports::*;
use hn_code_protocol::*;

use crate::samples::*;
use crate::server_bodies::{server_bodies, wire_error};

use BoundReason::{Malformed, OutOfRange, TooLong, TooMany, TooShort};

#[track_caller]
pub(crate) fn rejects<T: Validate>(value: &T, field: &str, reason: BoundReason) {
    match value.validate().map_err(|error| error.kind()) {
        Err(ErrorKind::Bound {
            field: actual,
            reason: actual_reason,
        }) => {
            assert_eq!(actual, field);
            assert_eq!(actual_reason, reason, "field {field}");
        }
        other => panic!("expected {field} {reason:?}, got {other:?}"),
    }
}

pub(crate) const K: [u8; 16] = [1; 16];

fn sid() -> SessionId {
    SessionId::from_bytes(K)
}

pub(crate) fn key() -> IdempotencyKey {
    IdempotencyKey::from_bytes(K)
}

pub(crate) fn ext_over(entries: usize, each: usize) -> Vec<Ext> {
    vec![
        Ext {
            tag: 1,
            body: WireBytes::new(vec![0; each]),
        };
        entries
    ]
}

#[test]
fn shared_types_reject_values_past_their_bounds() {
    rejects(
        &BlobRefW {
            media_type: s(129),
            ..blob_ref()
        },
        "media_type",
        TooLong,
    );
    for name in [String::new(), "a/b".to_owned(), "a\0b".to_owned(), s(256)] {
        let reason = match name.len() {
            0 => TooShort,
            256 => TooLong,
            _ => Malformed,
        };
        rejects(
            &AttachmentRefW {
                blob: blob_ref(),
                name,
            },
            "name",
            reason,
        );
    }
    rejects(
        &MessageContent::Inline {
            markdown: s(MAX_INLINE_TEXT + 1),
        },
        "markdown",
        TooLong,
    );
    rejects(
        &MessageContent::Blob {
            blob: blob_ref(),
            preview: s(MAX_PREVIEW + 1),
        },
        "preview",
        TooLong,
    );
    let mut state = item_state();
    if let Some(outcome) = state.outcome.as_mut() {
        outcome.message = s(MAX_OUTCOME_MESSAGE + 1);
    }
    rejects(&state, "outcome.message", TooLong);
    rejects(
        &PageToken::new(WireBytes::new(vec![0; MAX_PAGE_TOKEN + 1])),
        "page_token",
        TooLong,
    );
    rejects(
        &AllowRuleSpecW {
            tool: String::new(),
            ..rule_spec()
        },
        "tool",
        TooShort,
    );
    let long_glob = RuleMatcher::PathGlob(s(MAX_MATCHER_TEXT + 1))
        .to_open()
        .expect("encode");
    rejects(
        &AllowRuleSpecW {
            matcher: long_glob,
            ..rule_spec()
        },
        "matcher",
        TooLong,
    );
    let long_argv = RuleMatcher::ArgvPrefix(vec![s(MAX_MATCHER_TEXT / 2 + 1); 2]);
    rejects(
        &AllowRuleSpecW {
            matcher: long_argv.to_open().expect("encode"),
            ..rule_spec()
        },
        "matcher",
        TooLong,
    );
    rejects(
        &ProjectInfo {
            ext: ext_over(17, 0),
            ..project()
        },
        "ext",
        TooMany,
    );
    rejects(
        &ProjectInfo {
            ext: ext_over(2, 2_049),
            ..project()
        },
        "ext",
        TooLong,
    );
    rejects(&WireEvent { seq: 0, ..event() }, "seq", OutOfRange);
    rejects(
        &WireEvent {
            record: WireBytes::default(),
            ..event()
        },
        "record",
        TooShort,
    );
    rejects(
        &WireEvent {
            record: WireBytes::new(vec![0; MAX_EVENT_BYTES + 1]),
            ..event()
        },
        "record",
        TooLong,
    );
}

fn event() -> WireEvent {
    WireEvent {
        seq: 1,
        hash: WireEventHash::from_bytes([0; 32]),
        record: WireBytes::new(vec![0; 8]),
    }
}

#[test]
fn bootstrap_kinds_reject_values_past_their_bounds() {
    rejects(
        &Hello {
            codecs: vec![CodecName::new("json"); 5],
            ..hello()
        },
        "codecs",
        TooMany,
    );
    rejects(
        &Hello {
            codecs: vec![CodecName::new(s(17))],
            ..hello()
        },
        "codecs",
        TooLong,
    );
    let mut long_kind = hello();
    long_kind.client.kind = s(17);
    rejects(&long_kind, "client.kind", TooLong);
    rejects(
        &Hello {
            capabilities: vec![Capability::new("x"); 33],
            ..hello()
        },
        "capabilities",
        TooMany,
    );
    rejects(
        &Hello {
            capabilities: vec![Capability::new(s(33))],
            ..hello()
        },
        "capability",
        TooLong,
    );
    let mut unnamed = welcome();
    unnamed.device = Some(WelcomeDevice {
        id: DeviceId::from_bytes([0; 32]),
        name: String::new(),
    });
    rejects(&unnamed, "device.name", TooShort);
    let mut huge = welcome();
    huge.limits.max_body = u32::MAX;
    rejects(&huge, "limits.max_body", OutOfRange);
    let mut chunk = welcome();
    chunk.limits.max_blob_chunk = 49_153;
    rejects(&chunk, "limits.max_blob_chunk", OutOfRange);
    rejects(
        &Reject {
            message: s(257),
            ..reject()
        },
        "message",
        TooLong,
    );
    rejects(
        &Reject {
            code: RejectCode::new(""),
            ..reject()
        },
        "code",
        TooShort,
    );
}

#[test]
fn connection_and_pairing_kinds_reject_values_past_their_bounds() {
    rejects(
        &Goodbye {
            reason: GoodbyeReason::IDLE,
            message: s(257),
            retry_after_ms: None,
        },
        "message",
        TooLong,
    );
    let info = MasterInfo {
        master_id: MasterId::from_bytes([0; 32]),
        name: String::new(),
        provider_kinds: Vec::new(),
        modes: vec![Mode::ASK; 17],
        tools: Vec::new(),
        caps: MasterCaps {
            max_executing_sessions: 1,
            max_processes: 1,
        },
        ext: Vec::new(),
    };
    rejects(&info, "modes", TooMany);
    let tool = ToolInfoW {
        name: s(1),
        effects: vec![ToolEffect::NETWORK; 9],
        description: s(1),
    };
    rejects(
        &MasterInfo {
            modes: Vec::new(),
            tools: vec![tool],
            ..info.clone()
        },
        "tools.effects",
        TooMany,
    );
    let pair = Pair {
        invite_id: InviteId::from_bytes(K),
        code: PairingCode::from_bytes(K),
        device_name: String::new(),
        device_kind: DeviceKind::CLI,
    };
    rejects(&pair, "device_name", TooShort);
    rejects(
        &Pair {
            device_name: s(MAX_NAME + 1),
            ..pair
        },
        "device_name",
        TooLong,
    );
    for ttl_s in [MIN_INVITE_TTL_S - 1, MAX_INVITE_TTL_S + 1] {
        rejects(
            &CreateInvite {
                label: String::new(),
                ttl_s,
                idempotency_key: key(),
            },
            "ttl_s",
            OutOfRange,
        );
    }
    rejects(
        &CreateInvite {
            label: s(65),
            ttl_s: 60,
            idempotency_key: key(),
        },
        "label",
        TooLong,
    );
    let created = InviteCreated {
        invite_id: InviteId::from_bytes(K),
        code: PairingCode::from_bytes(K),
        master_id: MasterId::from_bytes([0; 32]),
        master_static_pub: StaticPub::from_bytes([0; 32]),
        endpoints: vec![s(1); 9],
        expires_at_ms: UnixMillis(0),
        uri: InviteUri::new(s(1)),
    };
    rejects(&created, "endpoints", TooMany);
    rejects(
        &InviteCreated {
            endpoints: vec![s(257)],
            ..created.clone()
        },
        "endpoints",
        TooLong,
    );
    rejects(
        &InviteCreated {
            endpoints: Vec::new(),
            uri: InviteUri::new(s(MAX_INVITE_URI + 1)),
            ..created
        },
        "uri",
        TooLong,
    );
    rejects(
        &DeviceList {
            devices: vec![device(); 257],
        },
        "devices",
        TooMany,
    );
    rejects(
        &RenameDevice {
            device_id: DeviceId::from_bytes([0; 32]),
            name: s(65),
            idempotency_key: key(),
        },
        "name",
        TooLong,
    );
}

#[test]
fn catalog_kinds_reject_values_past_their_bounds() {
    rejects(
        &ProjectInfo {
            repo_path: s(MAX_PATH + 1),
            ..project()
        },
        "repo_path",
        TooLong,
    );
    rejects(
        &ProjectInfo {
            name: String::new(),
            ..project()
        },
        "name",
        TooShort,
    );
    rejects(
        &ProjectList {
            projects: vec![project(); 257],
        },
        "projects",
        TooMany,
    );
    rejects(
        &SessionSummary {
            title: s(MAX_TITLE + 1),
            ..summary()
        },
        "title",
        TooLong,
    );
    let create = CreateSession {
        project_id: ProjectId::from_bytes(K),
        title: Some(String::new()),
        policy: None,
        idempotency_key: key(),
    };
    rejects(&create, "title", TooShort);
    rejects(
        &RenameSession {
            session_id: sid(),
            title: s(MAX_TITLE + 1),
            idempotency_key: key(),
        },
        "title",
        TooLong,
    );
    let list = ListSessions {
        project_id: None,
        include_archived: Archived::No,
        after: None,
        limit: 0,
    };
    rejects(&list, "limit", OutOfRange);
    rejects(
        &ListSessions {
            limit: 201,
            ..list.clone()
        },
        "limit",
        OutOfRange,
    );
    rejects(
        &ListSessions {
            after: Some(PageToken::new(WireBytes::new(vec![0; 65]))),
            limit: 1,
            ..list
        },
        "page_token",
        TooLong,
    );
    rejects(
        &SessionPage {
            sessions: vec![summary(); 201],
            next: None,
        },
        "sessions",
        TooMany,
    );
    let search = SearchSessions {
        query: String::new(),
        project_id: None,
        include_archived: Archived::No,
        limit: 1,
    };
    rejects(&search, "query", TooShort);
    rejects(
        &SearchSessions {
            query: s(1),
            limit: 101,
            ..search
        },
        "limit",
        OutOfRange,
    );
    let mut policy = policy();
    policy.allow_rules = vec![policy.allow_rules[0].clone(); 129];
    rejects(&SessionPolicyInfo { policy }, "allow_rules", TooMany);
}

fn turn_item() -> TurnItem {
    TurnItem {
        content: MessageContent::Inline { markdown: s(1) },
        attachments: Vec::new(),
        overrides: TurnOverrides::default(),
        delivery: Delivery::NextTurn,
    }
}

#[test]
fn work_item_payloads_reject_values_past_their_bounds() {
    let mut many = attachments();
    many.push(many[0].clone());
    rejects(
        &TurnItem {
            attachments: many.clone(),
            ..turn_item()
        },
        "attachments",
        TooMany,
    );
    let edit = EditAndResendItem {
        turn_id: TurnId::from_bytes(K),
        content: MessageContent::Inline {
            markdown: s(MAX_INLINE_TEXT + 1),
        },
        attachments: Vec::new(),
        overrides: TurnOverrides::default(),
    };
    rejects(&edit, "markdown", TooLong);
    let policy = SetPolicyItem {
        mode: None,
        default_profile: ProfileChoice::Keep,
        add_rules: vec![rule_spec(); 17],
        remove_rules: Vec::new(),
        approval_timeout: TimeoutChoice::Keep,
    };
    rejects(&policy, "add_rules", TooMany);
    rejects(
        &SetPolicyItem {
            add_rules: Vec::new(),
            remove_rules: vec![RuleId::from_bytes([1; 16]); 17],
            ..policy.clone()
        },
        "remove_rules",
        TooMany,
    );
    for seconds in [MIN_APPROVAL_TIMEOUT_S - 1, MAX_APPROVAL_TIMEOUT_S + 1] {
        rejects(
            &SetPolicyItem {
                add_rules: Vec::new(),
                approval_timeout: TimeoutChoice::Set(seconds),
                ..policy.clone()
            },
            "approval_timeout",
            OutOfRange,
        );
    }
    let execute = ExecuteItem {
        argv: Vec::new(),
        cwd: String::new(),
        timeout_s: 1,
    };
    rejects(&execute, "argv", TooShort);
    rejects(
        &ExecuteItem {
            argv: vec![s(1); 65],
            ..execute.clone()
        },
        "argv",
        TooMany,
    );
    rejects(
        &ExecuteItem {
            argv: vec![s(MAX_PATH + 1)],
            ..execute.clone()
        },
        "argv",
        TooLong,
    );
    for cwd in ["/abs", "a\0b"] {
        rejects(
            &ExecuteItem {
                argv: vec![s(1)],
                cwd: cwd.to_owned(),
                ..execute.clone()
            },
            "cwd",
            Malformed,
        );
    }
    for timeout_s in [0, 1_801] {
        rejects(
            &ExecuteItem {
                argv: vec![s(1)],
                timeout_s,
                ..execute.clone()
            },
            "timeout_s",
            OutOfRange,
        );
    }
    rejects(
        &SetTitleItem {
            title: s(MAX_TITLE + 1),
        },
        "title",
        TooLong,
    );
    let enqueue = EnqueueTurn {
        session_id: sid(),
        idempotency_key: key(),
        item: TurnItem {
            attachments: many,
            ..turn_item()
        },
    };
    rejects(&enqueue, "attachments", TooMany);
}

#[test]
fn queue_and_approval_kinds_reject_values_past_their_bounds() {
    rejects(
        &WorkItemSummary {
            preview: s(513),
            ..work_item()
        },
        "preview",
        TooLong,
    );
    let mut lane = work_item();
    lane.lane.key = Some(String::new());
    rejects(&lane, "lane.key", TooShort);
    rejects(
        &ListQueue {
            session_id: sid(),
            include_terminal: 65,
        },
        "include_terminal",
        OutOfRange,
    );
    rejects(
        &SubscribeQueue {
            session_id: sid(),
            from: None,
            include_terminal: 65,
        },
        "include_terminal",
        OutOfRange,
    );
    let target = StopTargetW {
        item_id: ItemId::from_bytes(K),
        state: item_state(),
    };
    rejects(
        &StopAccepted {
            stop_item_id: ItemId::from_bytes(K),
            targets: vec![target; 257],
            replayed: Replayed::No,
        },
        "targets",
        TooMany,
    );
    rejects(
        &QueuePage {
            items: vec![work_item(); 321],
            queue_change_seq: 0,
            page: Page::Last,
        },
        "items",
        TooMany,
    );
    let detail = WorkItemDetail {
        item: WorkItemSummary {
            kind: ItemKind::GENERATE_TITLE,
            ..work_item()
        },
        payload: WorkItemPayload::GenerateTitle.to_open().expect("encode"),
        attempts: Vec::new(),
        linked: vec![ItemId::from_bytes(K); 33],
    };
    rejects(&detail, "linked", TooMany);
    let respond = RespondApproval {
        session_id: sid(),
        approval_id: ApprovalId::from_bytes(K),
        decision: Decision::Deny { reason: s(1_025) },
        remember: None,
        idempotency_key: key(),
    };
    rejects(&respond, "reason", TooLong);
    rejects(
        &RespondApproval {
            decision: Decision::Approve,
            remember: Some(AllowRuleSpecW {
                tool: s(65),
                ..rule_spec()
            }),
            ..respond
        },
        "tool",
        TooLong,
    );
    for (note, reason) in [(String::new(), TooShort), (s(24_577), TooLong)] {
        rejects(
            &RespondPlan {
                session_id: sid(),
                plan_id: PlanId::from_bytes(K),
                expected_leaf: TurnId::from_bytes(K),
                answer: PlanAnswerW::Accept {
                    start: PlanStart::FRESH,
                    note: Some(note),
                },
                idempotency_key: key(),
            },
            "note",
            reason,
        );
    }
    for limit in [0, 65] {
        rejects(
            &ListApprovals {
                session_id: None,
                state: ApprovalFilter::Pending,
                before: None,
                limit,
            },
            "limit",
            OutOfRange,
        );
    }
}

#[test]
fn work_item_detail_requires_a_known_valid_matching_payload() {
    let mut detail = WorkItemDetail {
        item: WorkItemSummary {
            kind: ItemKind::GENERATE_TITLE,
            ..work_item()
        },
        payload: WorkItemPayload::GenerateTitle.to_open().expect("encode"),
        attempts: Vec::new(),
        linked: Vec::new(),
    };
    detail.payload = WorkItemPayload::Execute(ExecuteItem {
        argv: vec!["echo".to_owned()],
        cwd: String::new(),
        timeout_s: 1,
    })
    .to_open()
    .expect("encode");
    rejects(&detail, "payload", Malformed);

    detail.item.kind = ItemKind::EXECUTE;
    detail.payload = OpenEnum {
        tag: ItemKind::EXECUTE.get(),
        body: WireBytes::new(vec![0xff]),
    };
    rejects(&detail, "payload", Malformed);
}

#[test]
fn push_and_blob_kinds_reject_values_past_their_bounds() {
    rejects(&SessionEvents { events: Vec::new() }, "events", TooShort);
    rejects(
        &SessionEvents {
            events: vec![event(); MAX_PUSH_ENTRIES + 1],
        },
        "events",
        TooMany,
    );
    rejects(
        &QueueChanges {
            changes: Vec::new(),
        },
        "changes",
        TooShort,
    );
    rejects(
        &SessionListChanges {
            changes: Vec::new(),
        },
        "changes",
        TooShort,
    );
    rejects(
        &AttentionChanges {
            entries: Vec::new(),
        },
        "entries",
        TooShort,
    );
    let mut entry = attention();
    entry.state = AttentionState::AwaitingApproval {
        count: 2,
        approval_id: ApprovalId::from_bytes(K),
        tool: s(1),
        args_preview: s(513),
    }
    .to_open()
    .expect("encode");
    rejects(&entry, "state.args_preview", TooLong);
    entry.state = OpenEnum {
        tag: 1,
        body: WireBytes::new(vec![0xFF]),
    };
    rejects(&entry, "state", Malformed);
    let snapshot = BlockSnapshot {
        turn_id: TurnId::from_bytes(K),
        block_id: BlockId::from_bytes(K),
        block_kind: BlockKind::TEXT,
        upto_delta_seq: 0,
        omitted_prefix_bytes: 0,
        text: s(MAX_SNAPSHOT_TEXT + 1),
    };
    rejects(&snapshot, "text", TooLong);
    rejects(
        &BlockDelta {
            block_id: BlockId::from_bytes(K),
            delta_seq: 1,
            text: s(MAX_DELTA + 1),
        },
        "text",
        TooLong,
    );
    rejects(
        &ToolArgsDelta {
            tool_call_id: ToolCallId::from_bytes(K),
            delta_seq: 1,
            json_text: s(MAX_DELTA + 1),
        },
        "json_text",
        TooLong,
    );
    rejects(
        &ToolOutputDelta {
            tool_call_id: ToolCallId::from_bytes(K),
            stream: OutputStream::STDOUT,
            offset: 0,
            data: WireBytes::new(vec![0; MAX_DELTA + 1]),
        },
        "data",
        TooLong,
    );
    let digest = WireDigest::from_bytes([0; 32]);
    for len in [0, MAX_BLOB_CHUNK_POSTCARD as u32 + 1] {
        rejects(
            &ReadBlob {
                session_id: sid(),
                digest,
                offset: 0,
                len,
            },
            "len",
            OutOfRange,
        );
    }
    let listing = ListScratch {
        session_id: sid(),
        path: String::new(),
        after: None,
        limit: 1,
    };
    listing.validate().expect("the scratch folder itself");
    rejects(
        &ListScratch {
            path: s(MAX_PATH + 1),
            ..listing.clone()
        },
        "path",
        TooLong,
    );
    rejects(
        &ListScratch {
            path: "a\0".into(),
            ..listing.clone()
        },
        "path",
        Malformed,
    );
    for limit in [0, MAX_SCRATCH_ENTRIES as u16 + 1] {
        let listing = ListScratch {
            limit,
            ..listing.clone()
        };
        rejects(&listing, "limit", OutOfRange);
    }
    for (len, reason) in [(0, TooShort), (MAX_SCRATCH_NAME + 1, TooLong)] {
        let after = Some(WireBytes::new(vec![0; len]));
        rejects(
            &ListScratch {
                after,
                ..listing.clone()
            },
            "after",
            reason,
        );
    }
    let read = ReadScratch {
        session_id: sid(),
        path: "a/b".into(),
        offset: 1,
        len: 1,
        stamp: Some(digest),
    };
    read.validate().expect("a later chunk");
    rejects(
        &ReadScratch {
            stamp: None,
            ..read.clone()
        },
        "stamp",
        Malformed,
    );
    rejects(
        &ReadScratch {
            path: String::new(),
            ..read.clone()
        },
        "path",
        TooShort,
    );
    for len in [0, MAX_BLOB_CHUNK_POSTCARD as u32 + 1] {
        rejects(
            &ReadScratch {
                len,
                ..read.clone()
            },
            "len",
            OutOfRange,
        );
    }
    let chunk = PutBlobChunk {
        upload_id: UploadId::from_bytes(K),
        offset: 0,
        data: WireBytes::default(),
    };
    rejects(&chunk, "data", TooShort);
    rejects(
        &PutBlobChunk {
            data: WireBytes::new(vec![0; MAX_BLOB_CHUNK_POSTCARD + 1]),
            ..chunk
        },
        "data",
        TooLong,
    );
    let begin = PutBlobBegin {
        session_id: sid(),
        size: 0,
        digest,
        media_type: String::new(),
        name: None,
        idempotency_key: key(),
    };
    rejects(&begin, "size", OutOfRange);
    rejects(
        &PutBlobBegin {
            size: MAX_UPLOAD + 1,
            ..begin.clone()
        },
        "size",
        OutOfRange,
    );
    rejects(
        &PutBlobBegin {
            size: 1,
            name: Some(String::new()),
            ..begin
        },
        "name",
        TooShort,
    );
    rejects(
        &WireError {
            message: s(MAX_ERROR_MESSAGE + 1),
            ..wire_error()
        },
        "message",
        TooLong,
    );
}

fn open_page() -> OpenScriptPage {
    crate::server_bodies::server_bodies()
        .into_iter()
        .find_map(|body| match body {
            ServerBody::OpenScriptPage(page) => Some(page),
            _ => None,
        })
        .expect("a sample page")
}

type Break = fn(&mut OpenScriptW);

#[test]
fn an_open_script_page_names_one_running_script_and_its_open_children() {
    open_page().validate().unwrap();
    OpenScriptPage { open: None }.validate().unwrap();
    let breaks: [Break; 9] = [
        |open| open.script.status = Some(ToolStatusW::OK),
        |open| open.script.started = false,
        |open| open.script.tool = "run_command".into(),
        |open| open.script.origin = open.rows[0].origin.clone(),
        |open| open.head_seq = 1,
        |open| open.rows[0].status = Some(ToolStatusW::OK),
        |open| open.rows[0].origin = open.script.origin.clone(),
        |open| open.rows[0].requested_seq = open.script.requested_seq,
        |open| open.rows.push(open.rows[0].clone()),
    ];
    for (n, change) in breaks.into_iter().enumerate() {
        let mut page = open_page();
        change(page.open.as_deref_mut().unwrap());
        assert!(page.validate().is_err(), "break {n}");
    }
    let mut foreign = open_page();
    let open = foreign.open.as_deref_mut().unwrap();
    open.script.call_id = ToolCallId::from_bytes([9; 16]);
    rejects(&foreign, "page", Malformed);
    let mut short = open_page();
    short.open.as_deref_mut().unwrap().total = 0;
    rejects(&short, "rows", TooMany);
    let read = |byte_limit| ReadOpenScript {
        session_id: sid(),
        byte_limit,
    };
    rejects(&read(0), "byte_limit", OutOfRange);
    rejects(&read(MAX_SCRIPT_PAGE_BYTES + 1), "byte_limit", OutOfRange);
}

#[test]
fn a_proposed_diff_rejects_values_past_its_bounds() {
    let file = |path: String| DiffFileW {
        path,
        change: FileChangeW::MODIFIED,
        insertions: 1,
        deletions: 1,
    };
    let diff = |files: Vec<DiffFileW>, files_total| DiffSummaryW {
        blob: blob_ref(),
        files,
        files_total,
        insertions: 1,
        deletions: 1,
    };
    diff(vec![file(s(256)); 32], 40)
        .validate()
        .expect("at its bounds");
    rejects(&diff(vec![file(s(1)); 33], 40), "diff.files", TooMany);
    rejects(&diff(vec![file(s(257))], 1), "diff.path", TooLong);
    rejects(&diff(vec![file(String::new())], 1), "diff.path", TooShort);
    rejects(&diff(vec![file(s(1)); 2], 1), "diff.files_total", Malformed);
}

#[test]
fn context_usage_needs_a_window_size_and_a_model() {
    let ServerBody::ContextUsagePush(ContextUsagePush { usage }) = server_bodies()
        .into_iter()
        .find(|body| body.kind() == Kind::CONTEXT_USAGE_PUSH)
        .expect("a sample")
    else {
        panic!("another body");
    };
    let without_size = ContextUsageW {
        window: UsageWindowW::Known {
            tokens: 0,
            source: WindowSourceCode::USER,
            used_percent: 0,
            summary_percent: 0,
        },
        ..usage.clone()
    };
    rejects(&without_size, "window.tokens", OutOfRange);
    for (model, reason) in [(String::new(), TooShort), (s(129), TooLong)] {
        let usage = ContextUsageW {
            model,
            ..usage.clone()
        };
        rejects(&ContextUsagePush { usage }, "model", reason);
    }
}

#[test]
fn a_ready_plan_needs_a_title() {
    let entry = |title: String| AttentionEntryW {
        state: AttentionState::PlanReady {
            plan_id: PlanId::from_bytes(K),
            turn_id: None,
            title,
        }
        .to_open()
        .expect("encode"),
        ..attention()
    };
    rejects(&entry(String::new()), "state.title", TooShort);
    rejects(&entry(s(201)), "state.title", TooLong);
}

#[test]
fn a_question_names_models_that_fit() {
    let entry = |old: String, new: String| AttentionEntryW {
        state: AttentionState::AwaitingChoice {
            choice_id: SummaryChoiceId::from_bytes(K),
            old_model: old,
            new_model: new,
        }
        .to_open()
        .expect("encode"),
        ..attention()
    };
    rejects(&entry(String::new(), s(1)), "state.old_model", TooShort);
    rejects(&entry(s(1), s(129)), "state.new_model", TooLong);
    let info = server_bodies().into_iter().find_map(|body| match body {
        ServerBody::SummaryChoiceInfo(info) => Some(info),
        _ => None,
    });
    let info = info.expect("sample");
    let model = |model| ChoiceModelW {
        model,
        ..info.new.clone()
    };
    let old = SummaryChoiceInfo {
        old: model(s(129)),
        ..info.clone()
    };
    rejects(&old, "model", TooLong);
    let gone = SummaryChoiceInfo {
        state: SummaryChoiceStateW::Open {
            work: ChoiceWorkCode::MESSAGE,
            old: WriterOutlookW::Unusable {
                reason: ModelUnusableCode::OTHER_MODEL,
                model: Some(String::new()),
            },
            new: WriterOutlookW::TooLong {
                server: ServerAddress::of_url("http://localhost:1").expect("address"),
            },
        },
        ..info.clone()
    };
    rejects(&gone, "outlook.model", TooShort);
}

#[test]
fn a_waiting_session_names_its_question() {
    let push = SessionStatusPush {
        status: SessionStatus::AWAITING_CHOICE,
        pending_approvals: 0,
        oldest_approval: None,
        waiting_plan: None,
        open_choice: None,
        flags: SessionFlags {
            archived: Archived::No,
            unavailable: Availability::Ok,
        },
        head_seq: 1,
    };
    rejects(&push, "open_choice", OutOfRange);
}

#[test]
fn a_session_detail_bounds_the_path_of_its_scratch_folder() {
    let whole = server_bodies()
        .into_iter()
        .find_map(|body| match body {
            ServerBody::SessionDetail(detail) => Some(detail),
            _ => None,
        })
        .expect("a detail");
    whole.validate().expect("the longest path");
    for (path, reason) in [(String::new(), TooShort), (s(MAX_PATH + 1), TooLong)] {
        let detail = SessionDetail {
            scratch_root: Some(path),
            ..whole.clone()
        };
        rejects(&detail, "scratch_root", reason);
    }
}

#[test]
fn a_summary_focus_is_absent_or_has_text_within_its_bound() {
    let item = |focus: Option<usize>| SummariseItem {
        focus: focus.map(|bytes| "x".repeat(bytes)),
    };
    item(None).validate().expect("no focus");
    item(Some(2_048)).validate().expect("the longest");
    rejects(&item(Some(0)), "focus", TooShort);
    rejects(&item(Some(2_049)), "focus", TooLong);
}
