//! A turn with three scripts for `scripts` and `calls`: a short one, one longer than a
//! listing's preview yet inline in the history, and one stored as a blob.

use client_state::re_exports::{BlobDigest, MasterId, MessageId, ToolCallId};
use event_records::{
    ArgsContent, AutoHold, Content, EffectSet, EventBody, ExtList, Mode as RecordMode,
    PolicyDecision, SessionCreated, ToolCallRequested, ToolOrigin, ToolSubject, TurnOrigin,
    TurnStarted, UserMessage,
};
use protocol::{
    BlobRefW, ChildCursorW, ChildDigestW, ChildrenPage, ClientBody, Corr, Effects, FileCountsW,
    Live, ScriptCallW, ScriptCursorW, ScriptsPage, ServerBody, SessionEvents, SessionStatus,
    SubHead, SubId, Subscribed, ToolArgs, ToolArgsOf, ToolOriginW, ToolStatusW, ToolSubjectW,
    WireBytes, WireDigest, WireEventHash,
};

use crate::fake::{Reply, Shared};
use crate::script::{ITEM, PROJECT, SESSION, TURN, link_chain};

/// Calls the first script made.
pub(crate) const CALLS: u32 = 5;
/// A page smaller than this holds no row, so the master refuses it.
const ROW_BYTES: u32 = 4096;
const HEAD: u64 = 50;

pub(crate) const fn script_id(n: u8) -> ToolCallId {
    ToolCallId::from_bytes([100 + n; 16])
}

/// The source of script `n`.
pub(crate) fn source(n: u8) -> String {
    let filler = "await tools.search()\n".repeat([1, 200, 40_000][usize::from(n)]);
    format!("# Script {n}\n{filler}# end {n}")
}

fn args(n: u8) -> String {
    serde_json::json!({ "code": source(n) }).to_string()
}

fn digest(text: &str) -> WireDigest {
    WireDigest::from_bytes(BlobDigest::of(text.as_bytes()).into_bytes())
}

fn row(call_id: ToolCallId, origin: ToolOriginW, tool: &str, args: &str) -> ScriptCallW {
    ScriptCallW {
        call_id,
        turn_id: TURN,
        round: 1,
        origin,
        tool: tool.to_owned(),
        subject: ToolSubjectW::Delegated {
            short_description: String::new(),
        },
        args_digest: digest(args),
        args_size: args.len() as u64,
        args_preview: args.chars().take(protocol::MAX_PREVIEW).collect(),
        args: None,
        started: true,
        status: None,
        exit_code: None,
        duration_ms: None,
        partial_effects: Effects::NONE,
        capture: None,
        output: None,
        diff: None,
        summary: None,
        child_digest: None,
        requested_seq: 1,
    }
}

fn script(n: u8) -> ScriptCallW {
    let args = args(n);
    let origin = ToolOriginW::Model {
        provider_call_id: format!("call_{n}"),
        ordinal: u32::from(n),
    };
    let mut row = row(script_id(n), origin, "run_script", &args);
    row.requested_seq = 4 + u64::from(n);
    if n == 0 {
        row.status = Some(ToolStatusW::OK);
        row.child_digest = Some(files_digest());
    }
    row.args = (n == 2).then(|| BlobRefW {
        digest: digest(&args),
        size: args.len() as u64,
        media_type: String::from("application/json"),
    });
    row
}

/// A script that read three files and changed its scratch folder once, without calls.
fn files_digest() -> ChildDigestW {
    ChildDigestW {
        total: 0,
        started: 0,
        statuses: [0; 11],
        peak_open: 0,
        undelivered: 0,
        unconsumed_reads: 0,
        unreleased_effects: 0,
        world_changing_started: false,
        partial_effects: Effects::NONE,
        groups: Default::default(),
        notable: Vec::new(),
        notable_omitted: 0,
        nonzero_exit: 0,
        unreleased_first_names: Vec::new(),
        files: FileCountsW {
            files_read: 3,
            scratch_writes: 1,
            ..FileCountsW::default()
        },
    }
}

fn child(ordinal: u32) -> ScriptCallW {
    let origin = ToolOriginW::Script {
        parent: script_id(0),
        ordinal,
        line_hint: None,
    };
    let args = format!(r#"{{"path":"src/file_{ordinal}.rs"}}"#);
    let id = ToolCallId::from_bytes([200 + u8::try_from(ordinal).unwrap(); 16]);
    let mut row = row(id, origin, "read_file", &args);
    row.subject = ToolSubjectW::Paths {
        paths: vec![format!("src/file_{ordinal}.rs")],
        omitted: 0,
    };
    row.status = Some(ToolStatusW::OK);
    row.duration_ms = Some(20);
    row.requested_seq = 10 + u64::from(ordinal);
    row
}

fn events(master: MasterId) -> Vec<EventBody> {
    let mut events: Vec<EventBody> = vec![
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
            content: Content::Inline("run it".try_into().unwrap()),
            attachments: event_records::BoundedVec::default(),
            ext: ExtList::empty(),
        }
        .into(),
    ];
    events.extend((0..2).map(|n| {
        let args = args(n);
        EventBody::from(ToolCallRequested {
            turn_id: TURN,
            tool_call_id: script_id(n),
            round: 1,
            origin: ToolOrigin::Model {
                provider_call_id: format!("call_{n}").as_str().try_into().unwrap(),
                ordinal: u32::from(n),
            },
            subject: ToolSubject::Delegated {
                short_description: event_records::BoundedText::default(),
            },
            args_digest: BlobDigest::of(args.as_bytes()),
            args_size: args.len() as u64,
            tool_name: "run_script".try_into().unwrap(),
            args: ArgsContent::Inline(args.as_str().try_into().unwrap()),
            effects: EffectSet::default(),
            environment: None,
            decision: PolicyDecision::AutoAllowed,
            matched_rule: None,
            ext: ExtList::empty(),
        })
    }));
    events
}

/// Answers the reads of these commands; `None` for every other request.
pub(crate) fn respond(
    shared: &Shared,
    (corr, sub): (Corr, SubId),
    body: &ClientBody,
) -> Option<Vec<Reply>> {
    let head_hash = WireEventHash::from_bytes([1; 32]);
    let reply = match body {
        ClientBody::ReadScripts(read) => {
            assert_eq!((read.session_id, read.turn), (SESSION, TURN));
            assert!(read.byte_limit >= ROW_BYTES, "the page holds a row");
            let after = read.cursor.and_then(|cursor| {
                assert!(cursor.high_water <= HEAD && cursor.after < Some(cursor.high_water));
                cursor.after
            });
            let mut rows: Vec<_> = (0..3)
                .map(script)
                .filter(|row| Some(row.requested_seq) > after)
                .collect();
            let more = rows.len() > 2;
            rows.truncate(2);
            ServerBody::ScriptsPage(ScriptsPage {
                head_seq: HEAD,
                head_hash,
                total: 3,
                next: more.then(|| ScriptCursorW {
                    session_id: SESSION,
                    turn: TURN,
                    high_water: HEAD,
                    after: rows.last().map(|row| row.requested_seq),
                }),
                rows,
            })
        }
        ClientBody::ReadChildren(read) => {
            assert_eq!(read.parent, script_id(0));
            assert!(read.byte_limit >= ROW_BYTES, "the page holds a row");
            let start = read.cursor.map_or(0, |cursor| {
                assert!(cursor.high_water <= CALLS && cursor.next_ordinal < cursor.high_water);
                cursor.next_ordinal
            });
            let end = (start + 2).min(CALLS);
            ServerBody::ChildrenPage(ChildrenPage {
                head_seq: HEAD,
                head_hash,
                total: CALLS,
                rows: (start..end).map(child).collect(),
                next: (end < CALLS).then_some(ChildCursorW {
                    session_id: SESSION,
                    parent: script_id(0),
                    high_water: CALLS,
                    next_ordinal: end,
                }),
            })
        }
        ClientBody::ReadToolArgs(read) => {
            let n = (0..3).find(|n| read.of == ToolArgsOf::Call(script_id(*n)))?;
            let all = args(n);
            let start = usize::try_from(read.offset).unwrap();
            let end = (start + usize::try_from(read.len).unwrap()).min(all.len());
            ServerBody::ToolArgs(ToolArgs {
                of: read.of,
                digest: digest(&all),
                offset: read.offset,
                total_size: all.len() as u64,
                data: WireBytes::new(all.as_bytes()[start..end].to_vec()),
            })
        }
        ClientBody::GetSession(_) => {
            let answers = crate::queue_script::respond(shared, corr, body)?;
            return Some(
                answers
                    .into_iter()
                    .map(|(corr, sub, mut body)| {
                        if let ServerBody::SessionDetail(detail) = &mut body {
                            detail.active_leaf = Some(TURN);
                        }
                        (corr, sub, body)
                    })
                    .collect(),
            );
        }
        ClientBody::SubscribeSession(subscribe) => {
            let mut events = link_chain(events(shared.master_id()));
            let head = events.last().map_or(0, |event| event.seq);
            events.retain(|event| event.seq > subscribe.from.after_seq);
            return Some(vec![
                (
                    corr,
                    SubId(0),
                    ServerBody::Subscribed(Subscribed {
                        head: SubHead::Session {
                            head_seq: head,
                            head_hash: None,
                            status: SessionStatus::RUNNING,
                        },
                    }),
                ),
                (
                    Corr(0),
                    sub,
                    ServerBody::SessionEvents(SessionEvents { events }),
                ),
                (Corr(0), sub, ServerBody::Live(Live { next: head + 1 })),
            ]);
        }
        _ => return None,
    };
    Some(vec![(corr, SubId(0), reply)])
}
