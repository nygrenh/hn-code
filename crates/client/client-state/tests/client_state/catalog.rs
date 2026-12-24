//! Session list and project projection from the catalog feed.

use std::time::Duration;

use hn_code_client_state::TransportEvent;
use hn_code_client_state::view::{
    ClientEvent, IncludeArchived, Intent, IntentReply, IntentStatus, Mutation, ReadRequest,
    SessionStatus,
};
use protocol::{
    Archived, CatalogChange, CatalogChangeEntry, ClientBody, FeedCursor, Page, ProjectInfo,
    ProjectUpdated, Replayed, ServerBody, SessionListChanges, SessionListSnapshotPage, SessionPage,
    SessionUpdated, UnixMillis, WireActor,
};

use crate::common::{
    FEED_SUB, Harness, OTHER_SESSION, PROJECT, SESSION, disconnected, events, master, sends,
    statuses, summary,
};

fn project(name: &str, revision: u32) -> ProjectInfo {
    ProjectInfo {
        project_id: PROJECT,
        name: name.to_owned(),
        repo_path: String::from("/repo"),
        archived: Archived::No,
        created_by: WireActor::Master,
        created_at_ms: UnixMillis(1),
        revision,
        ext: Vec::new(),
        environment: None,
    }
}

fn page(
    more: Page,
    projects: Vec<ProjectInfo>,
    sessions: Vec<protocol::SessionSummary>,
    cursor: u64,
) -> ServerBody {
    ServerBody::SessionListSnapshotPage(SessionListSnapshotPage {
        page: more,
        projects,
        sessions,
        cursor: FeedCursor { seq: cursor },
    })
}

fn changes(entries: Vec<(u64, CatalogChange)>) -> ServerBody {
    ServerBody::SessionListChanges(SessionListChanges {
        changes: entries
            .into_iter()
            .map(|(seq, change)| CatalogChangeEntry { seq, change })
            .collect(),
    })
}

fn list(harness: &Harness) -> hn_code_client_state::view::SessionListView {
    harness.state.session_list(master()).unwrap()
}

#[test]
fn snapshot_pages_replace_the_projection_atomically_at_last() {
    let mut harness = Harness::ready();
    assert!(!list(&harness).loaded);
    let effects = harness.push(
        FEED_SUB,
        page(Page::More, vec![project("hn-code", 1)], Vec::new(), 0),
    );
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionListChanged { .. }))
    );
    assert!(
        list(&harness).projects.is_empty(),
        "nothing until the last page"
    );
    harness.push(
        FEED_SUB,
        page(Page::Last, Vec::new(), vec![summary(SESSION, "a", 5)], 10),
    );
    let view = list(&harness);
    assert!(view.loaded);
    assert_eq!(view.projects[0].name, "hn-code");
    assert_eq!(view.sessions[0].title, "a");
}

#[test]
fn sessions_sort_by_activity_and_group_by_project() {
    let mut harness = Harness::ready();
    harness.push(
        FEED_SUB,
        page(
            Page::Last,
            vec![project("hn-code", 1)],
            vec![summary(SESSION, "old", 5), summary(OTHER_SESSION, "new", 9)],
            10,
        ),
    );
    let view = list(&harness);
    assert_eq!(view.sessions[0].title, "new");
    assert_eq!(view.sessions_in(PROJECT).count(), 2);
}

#[test]
fn unknown_status_code_is_kept_not_rejected() {
    let mut harness = Harness::ready();
    harness.push(
        FEED_SUB,
        page(Page::Last, Vec::new(), vec![summary(SESSION, "a", 5)], 1),
    );
    assert_eq!(
        list(&harness).sessions[0].status,
        SessionStatus::Unknown(4242)
    );
}

#[test]
fn changes_apply_in_order_and_ones_at_or_below_the_cursor_are_skipped() {
    let mut harness = Harness::ready();
    harness.push(
        FEED_SUB,
        page(Page::Last, Vec::new(), vec![summary(SESSION, "a", 5)], 10),
    );
    harness.push(
        FEED_SUB,
        changes(vec![
            (
                10,
                CatalogChange::SessionUpsert(summary(SESSION, "stale", 6)),
            ),
            (11, CatalogChange::SessionUpsert(summary(SESSION, "b", 7))),
            (12, CatalogChange::ProjectUpsert(project("hn-code", 2))),
        ]),
    );
    let view = list(&harness);
    assert_eq!(view.sessions[0].title, "b");
    assert_eq!(view.projects[0].revision, 2);
    harness.push(
        FEED_SUB,
        changes(vec![(13, CatalogChange::SessionRemoved(SESSION))]),
    );
    assert!(list(&harness).sessions.is_empty());
}

#[test]
fn reconnect_resubscribes_the_feed_from_its_cursor() {
    let mut harness = Harness::ready();
    harness.push(FEED_SUB, page(Page::Last, Vec::new(), Vec::new(), 10));
    harness.push(
        FEED_SUB,
        changes(vec![(14, CatalogChange::SessionRemoved(SESSION))]),
    );
    harness.transport(TransportEvent::Closed);
    harness.advance(Duration::from_secs(60));
    let effects = harness.connect_ready();
    let frames = sends(&effects);
    let ClientBody::SubscribeSessionList(subscribe) = &frames[0].body else {
        panic!("feed subscribe");
    };
    assert_eq!(subscribe.from, Some(FeedCursor { seq: 14 }));
}

#[test]
fn half_received_snapshot_is_dropped_when_the_subscription_restarts() {
    let mut harness = Harness::ready();
    harness.push(
        FEED_SUB,
        page(Page::More, vec![project("half", 1)], Vec::new(), 0),
    );
    harness.transport(TransportEvent::Closed);
    harness.advance(Duration::from_secs(60));
    harness.connect_ready();
    harness.push(FEED_SUB, page(Page::Last, Vec::new(), Vec::new(), 1));
    assert!(list(&harness).projects.is_empty());
}

#[test]
fn row_with_an_impossible_timestamp_resyncs_instead_of_being_skipped() {
    let mut harness = Harness::ready();
    let effects = harness.push(
        FEED_SUB,
        page(Page::Last, Vec::new(), vec![summary(SESSION, "a", -1)], 1),
    );
    assert!(disconnected(&effects));
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::Protocol { .. }))
    );
}

#[test]
fn create_reply_adds_the_row_before_the_feed_does() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Mutate(Mutation::RegisterProject {
        master: master(),
        name: String::from("hn-code"),
        repo_path: String::from("/repo"),
    }));
    let corr = sends(&effects)[0].parts.corr;
    let effects = harness.reply(
        corr,
        ServerBody::ProjectUpdated(ProjectUpdated {
            project: project("hn-code", 2),
            replayed: Replayed::No,
        }),
    );
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(IntentReply::Project(_, _))]
    ));
    assert_eq!(list(&harness).projects[0].revision, 2);

    // An older revision in a later reply does not move the row backwards.
    let (_, effects) = harness.intent(Intent::Mutate(Mutation::RegisterProject {
        master: master(),
        name: String::from("hn-code"),
        repo_path: String::from("/repo"),
    }));
    let corr = sends(&effects)[0].parts.corr;
    harness.reply(
        corr,
        ServerBody::ProjectUpdated(ProjectUpdated {
            project: project("hn-code", 1),
            replayed: Replayed::Yes,
        }),
    );
    assert_eq!(list(&harness).projects[0].revision, 2);

    let (_, effects) = harness.intent(Intent::Mutate(Mutation::CreateSession {
        project: hn_code_client_state::view::Q::new(master(), PROJECT),
        title: None,
        policy: None,
    }));
    let corr = sends(&effects)[0].parts.corr;
    harness.reply(
        corr,
        ServerBody::SessionUpdated(SessionUpdated {
            session: summary(SESSION, "new", 1),
            replayed: Replayed::No,
        }),
    );
    assert_eq!(list(&harness).sessions.len(), 1);
}

#[test]
fn list_sessions_reply_converts_rows_and_keeps_the_page_cursor_opaque() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::ListSessions {
        master: master(),
        project: None,
        include_archived: IncludeArchived::No,
        after: None,
        limit: 10,
    }));
    let corr = sends(&effects)[0].parts.corr;
    let effects = harness.reply(
        corr,
        ServerBody::SessionPage(SessionPage {
            sessions: vec![summary(SESSION, "a", 5)],
            next: Some(protocol::PageToken::new(protocol::WireBytes::new(vec![1]))),
        }),
    );
    let found = statuses(&effects, id);
    let [IntentStatus::Completed(IntentReply::Sessions { rows, next })] = found.as_slice() else {
        panic!("sessions, got {found:?}");
    };
    assert_eq!(rows[0].id.master(), master());
    assert!(next.is_some());
    assert!(
        list(&harness).sessions.is_empty(),
        "a read does not patch the feed"
    );
}

#[test]
fn session_detail_reply_keeps_policy_rule_ids_and_unknown_matchers() {
    use hn_code_client_state::re_exports::RuleId;
    use hn_code_client_state::view::RuleMatcher as ViewMatcher;
    use protocol::{AllowRuleW, OpenEnum, RuleMatcher, SessionDetail, SessionPolicyW, ToolEffect};

    let known = RuleId::from_bytes([7; 16]);
    let unknown = RuleId::from_bytes([8; 16]);
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::GetSession(
        crate::common::qsession(),
    )));
    let corr = sends(&effects)[0].parts.corr;
    let rule = |rule_id, matcher| AllowRuleW {
        rule_id,
        tool: String::from("run_command"),
        effect: ToolEffect::RUN_PROCESS,
        matcher,
        environment: None,
    };
    let argv = RuleMatcher::ArgvPrefix(vec![String::from("cargo")]);
    let effects = harness.reply(
        corr,
        ServerBody::SessionDetail(SessionDetail {
            context: None,
            scratch_root: None,
            session: summary(SESSION, "a", 5),
            head_hash: None,
            active_leaf: None,
            policy: SessionPolicyW {
                mode: protocol::Mode::new(0),
                default_profile: None,
                allow_rules: vec![
                    rule(known, argv.to_open().unwrap()),
                    rule(unknown, OpenEnum::pack(999, &()).unwrap()),
                ],
                approval_timeout_s: None,
                as_of_seq: 3,
            },
        }),
    );
    let found = statuses(&effects, id);
    let [IntentStatus::Completed(IntentReply::SessionDetail(detail))] = found.as_slice() else {
        panic!("detail, got {found:?}");
    };
    assert_eq!(detail.approval_timeout, None);
    let rules = &detail.allow_rules;
    assert_eq!(rules.len(), 2);
    assert_eq!(rules[0].id, known);
    assert_eq!(
        rules[0].matcher,
        Some(ViewMatcher::ArgvPrefix(vec![String::from("cargo")]))
    );
    assert_eq!(rules[1].id, unknown);
    assert_eq!(
        rules[1].matcher, None,
        "an unknown matcher is kept, not dropped"
    );
}

#[test]
fn session_detail_validates_and_converts_approval_timeout() {
    use hn_code_client_state::view::IntentFailure;
    use protocol::{MAX_APPROVAL_TIMEOUT_S, MIN_APPROVAL_TIMEOUT_S, SessionDetail, SessionPolicyW};

    for (seconds, valid) in [
        (MIN_APPROVAL_TIMEOUT_S, true),
        (MAX_APPROVAL_TIMEOUT_S, true),
        (MIN_APPROVAL_TIMEOUT_S - 1, false),
        (MAX_APPROVAL_TIMEOUT_S + 1, false),
    ] {
        let mut harness = Harness::ready();
        let (id, effects) = harness.intent(Intent::Read(ReadRequest::GetSession(
            crate::common::qsession(),
        )));
        let corr = sends(&effects)[0].parts.corr;
        let effects = harness.reply(
            corr,
            ServerBody::SessionDetail(SessionDetail {
                context: None,
                scratch_root: None,
                session: summary(SESSION, "a", 5),
                head_hash: None,
                active_leaf: None,
                policy: SessionPolicyW {
                    mode: protocol::Mode::new(0),
                    default_profile: None,
                    allow_rules: vec![],
                    approval_timeout_s: Some(seconds),
                    as_of_seq: 3,
                },
            }),
        );
        let found = statuses(&effects, id);
        match found.as_slice() {
            [IntentStatus::Completed(IntentReply::SessionDetail(detail))] if valid => {
                assert_eq!(
                    detail.approval_timeout,
                    Some(std::time::Duration::from_secs(u64::from(seconds))),
                );
            }
            [IntentStatus::Failed(IntentFailure::MalformedResponse)] if !valid => {}
            _ => panic!("unexpected approval timeout status {found:?}"),
        }
    }
}

#[test]
fn a_session_learns_that_another_one_is_at_work_in_its_folder() {
    let mut harness = Harness::ready();
    harness.push(
        FEED_SUB,
        page(
            Page::Last,
            vec![project("hn-code", 1)],
            vec![summary(SESSION, "a", 5), summary(OTHER_SESSION, "b", 9)],
            10,
        ),
    );
    let mut view = list(&harness);
    let row = |view: &hn_code_client_state::view::SessionListView, id| {
        view.sessions
            .iter()
            .position(|row| *row.id.id() == id)
            .unwrap()
    };
    let (own, other) = (row(&view, SESSION), row(&view, OTHER_SESSION));
    let id = view.sessions[own].id;
    view.sessions[own].status = SessionStatus::Running;
    view.sessions[other].status = SessionStatus::Idle;
    assert!(!view.folder_shared(&id), "its own turn is not another's");
    for status in [SessionStatus::Running, SessionStatus::AwaitingApproval] {
        view.sessions[other].status = status;
        assert!(view.folder_shared(&id), "{status:?}");
    }
    view.sessions[other].project = id_base::ProjectId::from_bytes([99; 16]);
    assert!(
        !view.folder_shared(&id),
        "another project is another folder"
    );
}
