//! Request semantics: idempotency replay and conflict, catalog reads.

use protocol::{
    ClientBody, CreateSession, ErrorCode, ErrorDetail, GetSession, Kind, ListSessions,
    PreconditionCurrent, RegisterProject, Replayed, ServerBody, WireCodec,
};

use crate::{
    client::{Client, error},
    fixture::{Master, bounded},
    key, session,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repeated_key_replays_the_stored_answer_and_another_command_conflicts() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let first_session = session(&master, &mut client).await;
        let project = match client
            .request(ClientBody::GetSession(GetSession {
                session_id: first_session,
            }))
            .await
        {
            ServerBody::SessionDetail(detail) => detail.session.project_id,
            other => panic!("expected a session, got {other:?}"),
        };
        let create_key = key();
        let create = |title: &str| {
            ClientBody::CreateSession(CreateSession {
                project_id: project,
                title: Some(title.to_owned()),
                policy: None,
                idempotency_key: create_key,
            })
        };
        let first = match client.request(create("one")).await {
            ServerBody::SessionUpdated(updated) => updated,
            other => panic!("not created: {other:?}"),
        };
        assert_eq!(first.replayed, Replayed::No);
        let replay = match client.request(create("one")).await {
            ServerBody::SessionUpdated(updated) => updated,
            other => panic!("not replayed: {other:?}"),
        };
        assert_eq!(replay.replayed, Replayed::Yes);
        assert_eq!(replay.session.session_id, first.session.session_id);
        let conflict = error(client.request(create("two")).await);
        assert_eq!(conflict.code, ErrorCode::IDEMPOTENCY_CONFLICT);
        assert_eq!(
            conflict.detail().unwrap(),
            Some(ErrorDetail::IdempotencyConflict {
                original_kind: Kind::CREATE_SESSION
            })
        );
        let page = match client
            .request(ClientBody::ListSessions(ListSessions {
                project_id: Some(project),
                include_archived: protocol::Archived::No,
                after: None,
                limit: 50,
            }))
            .await
        {
            ServerBody::SessionPage(page) => page,
            other => panic!("not listed: {other:?}"),
        };
        assert_eq!(page.sessions.len(), 2, "the replay created nothing");
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registering_a_repository_twice_names_the_existing_project() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let register = || {
            ClientBody::RegisterProject(RegisterProject {
                name: String::from("repo"),
                repo_path: master.repo.to_string_lossy().into_owned(),
                default_branch: None,
                idempotency_key: key(),
            })
        };
        let project = match client.request(register()).await {
            ServerBody::ProjectUpdated(updated) => updated.project.project_id,
            other => panic!("not registered: {other:?}"),
        };
        let again = error(client.request(register()).await);
        assert_eq!(again.code, ErrorCode::PRECONDITION_FAILED);
        assert_eq!(
            again.detail().unwrap(),
            Some(ErrorDetail::PreconditionFailed {
                current: PreconditionCurrent::AlreadyRegistered(project)
                    .to_open()
                    .unwrap()
            })
        );
        let relative = ClientBody::RegisterProject(RegisterProject {
            name: String::from("rel"),
            repo_path: String::from("relative/path"),
            default_branch: None,
            idempotency_key: key(),
        });
        assert_eq!(
            error(client.request(relative).await).code,
            ErrorCode::INVALID_REQUEST
        );
        master.stop().await;
    })
    .await;
}
