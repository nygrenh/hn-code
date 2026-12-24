//! Session lifecycle and the turn-lane `Enqueue*` kinds: archive, unarchive, delete,
//! search, regenerate, edit-and-resend, branch switch, policy and title.

use id_base::{SessionId, TurnId};
use protocol::{
    AllowRuleSpecW, ArchiveSession, Archived, ClientBody, DeleteSession, EditAndResendItem,
    EnqueueEditAndResend, EnqueueGenerateTitle, EnqueueRegenerate, EnqueueSetActiveBranch,
    EnqueueSetPolicy, ErrorCode, ErrorDetail, GetSession, ItemKind, ListProfiles, MessageContent,
    NotFoundEntity, PreconditionCurrent, ProfileChoice, RegenerateItem, Replayed, RuleMatcher,
    SearchSessions, ServerBody, SessionStatus, SetActiveBranchItem, SetPolicyItem, TimeoutChoice,
    TurnOverrides, UnarchiveSession, WireCodec,
};

use crate::{
    client::{Client, error},
    fixture::{Master, Step, bounded, start_block, text},
    key, session, turn,
};

fn archive(session: SessionId, key: id_base::IdempotencyKey) -> ClientBody {
    ClientBody::ArchiveSession(ArchiveSession {
        session_id: session,
        idempotency_key: key,
    })
}

fn precondition(body: ServerBody) -> PreconditionCurrent {
    let refused = error(body);
    assert_eq!(refused.code, ErrorCode::PRECONDITION_FAILED);
    match refused.detail().unwrap() {
        Some(ErrorDetail::PreconditionFailed { current }) => {
            PreconditionCurrent::from_open(&current).unwrap().unwrap()
        }
        other => panic!("expected a precondition, got {other:?}"),
    }
}

pub(crate) fn not_found(body: ServerBody) -> NotFoundEntity {
    match error(body).detail().unwrap() {
        Some(ErrorDetail::NotFound { entity }) => entity,
        other => panic!("expected not_found, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archived_session_refuses_work_until_it_is_unarchived() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        let archive_key = key();
        let archived = match client.request(archive(session, archive_key)).await {
            ServerBody::SessionUpdated(updated) => updated,
            other => panic!("not archived: {other:?}"),
        };
        assert_eq!(archived.session.flags.archived, Archived::Yes);
        assert_eq!(archived.replayed, Replayed::No);
        let replay = match client.request(archive(session, archive_key)).await {
            ServerBody::SessionUpdated(updated) => updated,
            other => panic!("not replayed: {other:?}"),
        };
        assert_eq!(replay.replayed, Replayed::Yes);
        assert_eq!(
            precondition(client.request(turn(session, "hello")).await),
            PreconditionCurrent::Archived
        );
        let unarchived = match client
            .request(ClientBody::UnarchiveSession(UnarchiveSession {
                session_id: session,
                idempotency_key: key(),
            }))
            .await
        {
            ServerBody::SessionUpdated(updated) => updated,
            other => panic!("not unarchived: {other:?}"),
        };
        assert_eq!(unarchived.session.flags.archived, Archived::No);
        master
            .factory
            .provider
            .push(crate::fixture::text_round("ok"));
        assert!(matches!(
            client.request(turn(session, "hello")).await,
            ServerBody::Enqueued(_)
        ));
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archiving_a_session_with_work_is_refused_as_session_busy() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        master
            .factory
            .provider
            .push(vec![start_block(), text("busy"), Step::Hang]);
        assert!(matches!(
            client.request(turn(session, "work")).await,
            ServerBody::Enqueued(_)
        ));
        match precondition(client.request(archive(session, key())).await) {
            PreconditionCurrent::SessionBusy(status) => {
                assert!(
                    status == SessionStatus::QUEUED || status == SessionStatus::RUNNING,
                    "busy with work: {status:?}"
                );
            }
            other => panic!("expected session_busy, got {other:?}"),
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_session_is_gone_and_a_retry_replays_the_delete() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let session = session(&master, &mut client).await;
        let delete_key = key();
        let delete = || {
            ClientBody::DeleteSession(DeleteSession {
                session_id: session,
                idempotency_key: delete_key,
            })
        };
        match client.request(delete()).await {
            ServerBody::SessionDeleted(deleted) => {
                assert_eq!(deleted.session_id, session);
                assert_eq!(deleted.replayed, Replayed::No);
            }
            other => panic!("not deleted: {other:?}"),
        }
        match client.request(delete()).await {
            ServerBody::SessionDeleted(deleted) => assert_eq!(deleted.replayed, Replayed::Yes),
            other => panic!("not replayed: {other:?}"),
        }
        let gone = client
            .request(ClientBody::GetSession(GetSession {
                session_id: session,
            }))
            .await;
        assert_eq!(not_found(gone), NotFoundEntity::SESSION);
        assert!(
            !master
                .data
                .join("sessions")
                .join(session.to_string())
                .exists(),
            "the session directory is removed"
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_finds_titles_case_insensitively_and_lists_the_title_profile() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        let search = |query: &str, limit: u16| {
            ClientBody::SearchSessions(SearchSessions {
                query: query.to_owned(),
                project_id: None,
                include_archived: Archived::No,
                limit,
            })
        };
        match client.request(search("TES", 10)).await {
            ServerBody::SessionPage(page) => {
                assert_eq!(page.sessions.len(), 1);
                assert_eq!(page.sessions[0].session_id, session);
                assert_eq!(page.next, None);
            }
            other => panic!("not searched: {other:?}"),
        }
        match client.request(search("nothing like it", 10)).await {
            ServerBody::SessionPage(page) => assert!(page.sessions.is_empty()),
            other => panic!("not searched: {other:?}"),
        }
        match client
            .request(ClientBody::ListProfiles(ListProfiles {}))
            .await
        {
            ServerBody::ProfileList(list) => assert_eq!(list.title_profile, None),
            other => panic!("not listed: {other:?}"),
        }
        master.stop().await;
    })
    .await;
}

fn regenerate(session: SessionId, turn: TurnId) -> ClientBody {
    ClientBody::EnqueueRegenerate(EnqueueRegenerate {
        session_id: session,
        idempotency_key: key(),
        item: RegenerateItem {
            turn_id: turn,
            overrides: TurnOverrides::default(),
        },
    })
}

fn set_policy(session: SessionId, add_rules: Vec<AllowRuleSpecW>) -> ClientBody {
    ClientBody::EnqueueSetPolicy(EnqueueSetPolicy {
        session_id: session,
        idempotency_key: key(),
        item: SetPolicyItem {
            mode: Some(protocol::Mode::AGENT),
            default_profile: ProfileChoice::Keep,
            add_rules,
            remove_rules: Vec::new(),
            approval_timeout: TimeoutChoice::Set(60),
        },
    })
}

fn argv_rule(words: &[&str]) -> AllowRuleSpecW {
    AllowRuleSpecW {
        tool: String::from("run_command"),
        effect: protocol::ToolEffect::RUN_PROCESS,
        matcher: RuleMatcher::ArgvPrefix(words.iter().map(|word| (*word).to_owned()).collect())
            .to_open()
            .unwrap(),
        environment: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turn_lane_kinds_queue_their_items_and_unknown_turns_are_not_found() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        let unknown = TurnId::random().unwrap();
        let title = ClientBody::EnqueueGenerateTitle(EnqueueGenerateTitle {
            session_id: session,
            idempotency_key: key(),
        });
        assert_eq!(
            not_found(client.request(title).await),
            NotFoundEntity::TURN,
            "an empty session has no turn to title"
        );
        assert_eq!(
            not_found(client.request(regenerate(session, unknown)).await),
            NotFoundEntity::TURN
        );
        let edit = ClientBody::EnqueueEditAndResend(EnqueueEditAndResend {
            session_id: session,
            idempotency_key: key(),
            item: EditAndResendItem {
                turn_id: unknown,
                content: MessageContent::Inline {
                    markdown: String::from("again"),
                },
                attachments: Vec::new(),
                overrides: TurnOverrides::default(),
            },
        });
        assert_eq!(not_found(client.request(edit).await), NotFoundEntity::TURN);
        let branch = ClientBody::EnqueueSetActiveBranch(EnqueueSetActiveBranch {
            session_id: session,
            idempotency_key: key(),
            item: SetActiveBranchItem {
                leaf_turn_id: unknown,
            },
        });
        assert_eq!(
            not_found(client.request(branch).await),
            NotFoundEntity::TURN
        );
        match client
            .request(set_policy(session, vec![argv_rule(&["cargo", "test"])]))
            .await
        {
            ServerBody::Enqueued(enqueued) => {
                assert_eq!(enqueued.item.kind, ItemKind::SET_POLICY);
            }
            other => panic!("policy not queued: {other:?}"),
        }
        let refused = error(
            client
                .request(set_policy(session, vec![argv_rule(&["two words"])]))
                .await,
        );
        assert_eq!(
            refused.detail().unwrap(),
            Some(ErrorDetail::InvalidRequest {
                field: String::from("add_rules.matcher"),
                reason: protocol::InvalidRequestReason::MALFORMED,
            }),
            "an argv word with a space cannot be matched"
        );
        master.stop().await;
    })
    .await;
}
