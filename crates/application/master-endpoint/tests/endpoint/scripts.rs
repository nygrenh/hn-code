//! Script reads through the endpoint in both codecs: parents, children and approval
//! arguments page exactly, and foreign cursors, ranges and rules are refused.

use event_records::EventBody;
use std::collections::HashSet;

use id_base::{ApprovalId, SessionId, ToolCallId, TurnId};
use protocol::{
    ApprovalFilter, ApprovalList, ApprovalSummaryW, ChildCursorW, ClientBody, Decision, DeltaMode,
    ErrorCode, ErrorDetail, ListApprovals, NotFoundEntity, OpenScriptW, ReadChildren,
    ReadOpenScript, ReadScripts, ReadToolArgs, RespondApproval, RuleMatcher, ScriptCallW,
    ScriptCursorW, ServerBody, SubId, ToolArgsOf, ToolEffect, ToolOriginW, WireCodec,
};

use crate::{
    approvals::script_round,
    client::{Client, error},
    fixture::{Master, bounded, text_round},
    key, session_in,
    streaming::{body, events_until, subscribe, subscribed},
    turn,
};

const EVENTS: SubId = SubId(12);

async fn approvals(
    client: &mut Client,
    session: SessionId,
    before: Option<u64>,
    limit: u16,
) -> ApprovalList {
    match client
        .request(ClientBody::ListApprovals(ListApprovals {
            session_id: Some(session),
            state: ApprovalFilter::Pending,
            before,
            limit,
        }))
        .await
    {
        ServerBody::ApprovalList(list) => list,
        other => panic!("not listed: {other:?}"),
    }
}

async fn args(
    client: &mut Client,
    session: SessionId,
    of: ToolArgsOf,
    offset: u64,
    len: u32,
) -> ServerBody {
    client
        .request(ClientBody::ReadToolArgs(ReadToolArgs {
            session_id: session,
            of,
            offset,
            len,
        }))
        .await
}

/// Starts a script and returns every pending approval, newest first, read in pages of two.
async fn script(
    master: &Master,
    client: &mut Client,
    commands: &[&str],
) -> (SessionId, TurnId, Vec<ApprovalSummaryW>) {
    master
        .factory
        .provider
        .push(script_round("call-1", commands));
    master.factory.provider.push(text_round("done"));
    let session = session_in(master, client, protocol::Mode::AGENT).await;
    client.request(turn(session, "run them")).await;
    subscribed(client, EVENTS, subscribe(session, None, DeltaMode::Off)).await;
    let mut events = Vec::new();
    for _command in commands {
        events_until(client, EVENTS, &mut events, |body| {
            matches!(body, EventBody::ApprovalRequested(_))
        })
        .await;
    }
    let mut rows = Vec::new();
    let mut before = None;
    loop {
        let page = approvals(client, session, before, 2).await;
        assert!(page.approvals.len() <= 2);
        rows.extend(page.approvals);
        match page.next {
            Some(next) => before = Some(next),
            None => break,
        }
    }
    assert_eq!(rows.len(), commands.len());
    (session, rows[0].turn_id, rows)
}

async fn parents(client: &mut Client, session: SessionId, turn: TurnId) -> Vec<ScriptCallW> {
    match client
        .request(ClientBody::ReadScripts(ReadScripts {
            session_id: session,
            turn,
            cursor: None,
            byte_limit: 60 * 1024,
        }))
        .await
    {
        ServerBody::ScriptsPage(page) => {
            assert_eq!(page.next, None);
            assert_eq!(page.total, 1);
            page.rows
        }
        other => panic!("no scripts: {other:?}"),
    }
}

async fn children(
    client: &mut Client,
    session: SessionId,
    parent: ToolCallId,
    cursor: Option<ChildCursorW>,
    byte_limit: u32,
) -> ServerBody {
    client
        .request(ClientBody::ReadChildren(ReadChildren {
            session_id: session,
            parent,
            cursor,
            byte_limit,
        }))
        .await
}

async fn approve_all(client: &mut Client, session: SessionId, rows: &[ApprovalSummaryW]) {
    for row in rows {
        match client
            .request(ClientBody::RespondApproval(RespondApproval {
                session_id: session,
                approval_id: row.approval_id,
                decision: Decision::Approve,
                remember: None,
                idempotency_key: key(),
            }))
            .await
        {
            ServerBody::ApprovalResponded(_) => {}
            other => panic!("not answered: {other:?}"),
        }
    }
    let mut events = Vec::new();
    loop {
        if let ServerBody::SessionEvents(batch) = client.push(EVENTS).await {
            events.extend(batch.events);
            if events
                .iter()
                .any(|event| matches!(body(event), EventBody::TurnFinished(_)))
            {
                return;
            }
        }
    }
}

async fn a_script_reads_back(codec: WireCodec) {
    let master = Master::start().await;
    let mut client = Client::paired(&master, codec).await;
    let commands = ["one", "two", "three", "four", "five"];
    let (session, turn, rows) = script(&master, &mut client, &commands).await;

    let parent = parents(&mut client, session, turn).await.remove(0);
    assert_eq!(parent.tool, "run_script");
    assert!(matches!(parent.origin, ToolOriginW::Model { .. }));
    assert_eq!(parent.status, None);
    assert_eq!(parent.child_digest, None, "not final while the script runs");
    approve_all(&mut client, session, &rows).await;

    let parent = parents(&mut client, session, turn).await.remove(0);
    let digest = parent.child_digest.expect("final counts");
    assert_eq!((digest.total, digest.started), (5, 5));
    assert_eq!(digest.statuses, [5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);

    let mut seen = Vec::new();
    let mut cursor = None;
    let mut pages = 0;
    loop {
        let page = match children(&mut client, session, parent.call_id, cursor, 6_000).await {
            ServerBody::ChildrenPage(page) => page,
            other => panic!("no children: {other:?}"),
        };
        assert_eq!(page.total, 5);
        pages += 1;
        seen.extend(page.rows);
        match page.next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert!(pages > 1, "the byte budget splits the rows");
    let ordinals: Vec<_> = seen
        .iter()
        .map(|row| match row.origin {
            ToolOriginW::Script {
                parent: of,
                ordinal,
                ..
            } => {
                assert_eq!(of, parent.call_id);
                ordinal
            }
            ToolOriginW::Model { .. } => panic!("a child has a script origin"),
        })
        .collect();
    assert_eq!(ordinals, [0, 1, 2, 3, 4]);
    assert!(seen[0].args_preview.contains("one"));

    // A bound past the committed children, and a script cursor past the head.
    let forged = ChildCursorW {
        session_id: session,
        parent: parent.call_id,
        high_water: 6,
        next_ordinal: 5,
    };
    let refused = error(children(&mut client, session, parent.call_id, Some(forged), 6_000).await);
    assert_eq!(refused.code, ErrorCode::INVALID_REQUEST);
    let refused = error(
        client
            .request(ClientBody::ReadScripts(ReadScripts {
                session_id: session,
                turn,
                cursor: Some(ScriptCursorW {
                    session_id: session,
                    turn,
                    high_water: 1_000_000,
                    after: Some(1),
                }),
                byte_limit: 6_000,
            }))
            .await,
    );
    assert_eq!(refused.code, ErrorCode::INVALID_REQUEST);
    let unknown = ToolCallId::from_bytes([9; 16]);
    let missing = error(children(&mut client, session, unknown, None, 6_000).await);
    assert_eq!(missing.code, ErrorCode::NOT_FOUND);
    assert_eq!(
        missing.detail().unwrap(),
        Some(ErrorDetail::NotFound {
            entity: NotFoundEntity::TOOL_CALL
        })
    );
    master.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_script_and_its_children_read_back_in_postcard() {
    bounded(a_script_reads_back(WireCodec::Postcard)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_script_and_its_children_read_back_in_json() {
    bounded(a_script_reads_back(WireCodec::Json)).await;
}

async fn open_script(client: &mut Client, session: SessionId, byte_limit: u32) -> ServerBody {
    client
        .request(ClientBody::ReadOpenScript(ReadOpenScript {
            session_id: session,
            byte_limit,
        }))
        .await
}

fn open(body: ServerBody) -> Option<OpenScriptW> {
    match body {
        ServerBody::OpenScriptPage(page) => page.open.map(|open| *open),
        other => panic!("no open script: {other:?}"),
    }
}

async fn the_running_script_lists_its_open_children(codec: WireCodec) {
    let master = Master::start().await;
    let mut client = Client::paired(&master, codec).await;
    let commands = ["one", "two", "three", "four", "five"];
    let (session, turn, rows) = script(&master, &mut client, &commands).await;

    let running = open(open_script(&mut client, session, 60 * 1024).await).expect("it runs");
    assert_eq!(
        running.script.call_id,
        parents(&mut client, session, turn).await[0].call_id
    );
    assert_eq!((running.total, running.rows.len()), (5, 5));
    let asked: HashSet<_> = rows.iter().map(|row| row.tool_call_id).collect();
    let listed: HashSet<_> = running.rows.iter().map(|row| row.call_id).collect();
    assert_eq!(listed, asked);
    assert!(running.rows.iter().all(|row| !row.started));

    // Children that do not fit are still counted.
    let cut = open(open_script(&mut client, session, 6_000).await).expect("it runs");
    assert_eq!(cut.total, 5);
    assert!((1..5).contains(&cut.rows.len()), "{}", cut.rows.len());
    assert_eq!(cut.rows[..], running.rows[..cut.rows.len()]);

    let refused = error(open_script(&mut client, session, 1).await);
    assert_eq!(refused.code, ErrorCode::INVALID_REQUEST);
    let unknown = SessionId::from_bytes([9; 16]);
    let missing = error(open_script(&mut client, unknown, 6_000).await);
    assert_eq!(missing.code, ErrorCode::NOT_FOUND);

    approve_all(&mut client, session, &rows).await;
    assert_eq!(open(open_script(&mut client, session, 6_000).await), None);
    master.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_running_script_lists_its_open_children_in_postcard() {
    bounded(the_running_script_lists_its_open_children(
        WireCodec::Postcard,
    ))
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_running_script_lists_its_open_children_in_json() {
    bounded(the_running_script_lists_its_open_children(WireCodec::Json)).await;
}

async fn arguments_read_exactly(codec: WireCodec, chunk: u32) {
    let master = Master::start().await;
    let mut client = Client::paired(&master, codec).await;
    let long = "x".repeat(60_000);
    let (session, _turn, rows) = script(&master, &mut client, &["x*60000"]).await;
    let row = &rows[0];
    let approval = ToolArgsOf::Approval(row.approval_id);
    let call = ToolArgsOf::Call(row.tool_call_id);
    let exact = format!("{{\"command\":\"{long}\"}}");
    assert_eq!(row.args_size, exact.len() as u64);
    for asked in [approval, call] {
        let mut read = Vec::new();
        while read.len() < exact.len() {
            match args(&mut client, session, asked, read.len() as u64, chunk).await {
                ServerBody::ToolArgs(part) => {
                    assert_eq!(part.of, asked);
                    assert_eq!(part.digest, row.args_digest);
                    assert_eq!(part.total_size, row.args_size);
                    assert!(!part.data.is_empty());
                    read.extend_from_slice(part.data.as_slice());
                }
                other => panic!("no arguments: {other:?}"),
            }
        }
        assert_eq!(read, exact.as_bytes());
    }
    let asked = call;

    let past = args(&mut client, session, asked, row.args_size + 1, 1).await;
    assert_eq!(error(past).code, ErrorCode::INVALID_REQUEST);
    if codec == WireCodec::Json {
        let wide = args(&mut client, session, asked, 0, chunk + 1).await;
        assert_eq!(error(wide).code, ErrorCode::INVALID_REQUEST);
    }
    let unknown = ApprovalId::from_bytes([9; 16]);
    let unknown_call = ToolArgsOf::Call(ToolCallId::from_bytes([9; 16]));
    for of in [ToolArgsOf::Approval(unknown), unknown_call] {
        let missing = args(&mut client, session, of, 0, 1).await;
        assert_eq!(error(missing).code, ErrorCode::NOT_FOUND);
    }
    approve_all(&mut client, session, &rows).await;
    master.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn approval_arguments_read_exactly_in_postcard() {
    let chunk = u32::try_from(protocol::MAX_BLOB_CHUNK_POSTCARD).unwrap();
    bounded(arguments_read_exactly(WireCodec::Postcard, chunk)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn approval_arguments_read_exactly_in_json() {
    let chunk = u32::try_from(protocol::MAX_BLOB_CHUNK_JSON).unwrap();
    bounded(arguments_read_exactly(WireCodec::Json, chunk)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_an_offered_rule_can_be_remembered() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let (session, _turn, rows) = script(&master, &mut client, &["one"]).await;
        let row = &rows[0];
        assert_eq!(row.effects, [ToolEffect::RUN_PROCESS]);
        let offered = row.remember_scopes.first().expect("an offer").clone();
        assert_eq!(offered.tool, "run_command");
        let mut other = offered.clone();
        other.matcher = RuleMatcher::ArgvPrefix(vec![String::from("sudo")])
            .to_open()
            .unwrap();
        let mut answer = RespondApproval {
            session_id: session,
            approval_id: row.approval_id,
            decision: Decision::Approve,
            remember: Some(other),
            idempotency_key: key(),
        };
        let refused = error(
            client
                .request(ClientBody::RespondApproval(answer.clone()))
                .await,
        );
        assert_eq!(refused.code, ErrorCode::INVALID_REQUEST);
        assert_eq!(
            approvals(&mut client, session, None, 1)
                .await
                .approvals
                .len(),
            1,
            "a refused answer leaves the approval pending"
        );
        answer.remember = Some(offered);
        answer.idempotency_key = key();
        assert!(matches!(
            client.request(ClientBody::RespondApproval(answer)).await,
            ServerBody::ApprovalResponded(_)
        ));
        master.stop().await;
    })
    .await;
}
