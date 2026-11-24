//! `UpdateProject`, `ArchiveProject` and `UnarchiveProject`: revision preconditions,
//! active sessions, not found.

use id_base::ProjectId;
use protocol::{
    ArchiveProject, ArchiveSession, Archived, ClientBody, ErrorCode, ErrorDetail, GetSession,
    ListProjects, NotFoundEntity, PreconditionCurrent, ProjectInfo, Replayed, ServerBody,
    UnarchiveProject, UpdateProject, WireCodec,
};

use crate::{
    client::{Client, error},
    fixture::{Master, bounded},
    key, session,
};

fn rename(project: ProjectId, revision: u32, name: &str) -> ClientBody {
    ClientBody::UpdateProject(UpdateProject {
        project_id: project,
        expected_revision: revision,
        name: Some(name.to_owned()),
        default_branch: None,
        idempotency_key: key(),
    })
}

fn archive(project: ProjectId) -> ClientBody {
    ClientBody::ArchiveProject(ArchiveProject {
        project_id: project,
        idempotency_key: key(),
    })
}

fn updated(body: ServerBody) -> ProjectInfo {
    match body {
        ServerBody::ProjectUpdated(updated) => {
            assert_eq!(updated.replayed, Replayed::No);
            updated.project
        }
        other => panic!("project not updated: {other:?}"),
    }
}

fn precondition(body: ServerBody) -> PreconditionCurrent {
    let error = error(body);
    assert_eq!(error.code, ErrorCode::PRECONDITION_FAILED);
    match error.detail().unwrap() {
        Some(ErrorDetail::PreconditionFailed { current }) => {
            PreconditionCurrent::from_open(&current).unwrap().unwrap()
        }
        other => panic!("not a precondition: {other:?}"),
    }
}

fn project_not_found(body: ServerBody) {
    let error = error(body);
    assert_eq!(error.code, ErrorCode::NOT_FOUND);
    assert_eq!(
        error.detail().unwrap(),
        Some(ErrorDetail::NotFound {
            entity: NotFoundEntity::PROJECT
        })
    );
}

async fn listed(client: &mut Client, include_archived: Archived) -> Vec<ProjectInfo> {
    match client
        .request(ClientBody::ListProjects(ListProjects { include_archived }))
        .await
    {
        ServerBody::ProjectList(list) => list.projects,
        other => panic!("not listed: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_needs_the_current_revision_and_an_existing_project() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        session(&master, &mut client).await;
        let [project]: [ProjectInfo; 1] =
            listed(&mut client, Archived::Yes).await.try_into().unwrap();
        let id = project.project_id;
        let stale = precondition(
            client
                .request(rename(id, project.revision + 1, "ahead"))
                .await,
        );
        assert_eq!(stale, PreconditionCurrent::Revision(project.revision));
        let renamed = updated(
            client
                .request(rename(id, project.revision, "renamed"))
                .await,
        );
        assert_eq!(renamed.name, "renamed");
        assert_eq!(renamed.revision, project.revision + 1);
        let stale = precondition(client.request(rename(id, project.revision, "late")).await);
        assert_eq!(stale, PreconditionCurrent::Revision(renamed.revision));
        assert_eq!(listed(&mut client, Archived::Yes).await, vec![renamed]);
        project_not_found(
            client
                .request(rename(ProjectId::random().unwrap(), 1, "ghost"))
                .await,
        );
        let zero = error(client.request(rename(id, 0, "zero")).await);
        assert_eq!(zero.code, ErrorCode::INVALID_REQUEST);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archiving_a_project_is_refused_while_a_session_is_active() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session_id = session(&master, &mut client).await;
        let project = match client
            .request(ClientBody::GetSession(GetSession { session_id }))
            .await
        {
            ServerBody::SessionDetail(detail) => detail.session.project_id,
            other => panic!("expected a session, got {other:?}"),
        };
        assert_eq!(
            precondition(client.request(archive(project)).await),
            PreconditionCurrent::ActiveSessions(1)
        );
        assert_eq!(listed(&mut client, Archived::No).await.len(), 1);
        match client
            .request(ClientBody::ArchiveSession(ArchiveSession {
                session_id,
                idempotency_key: key(),
            }))
            .await
        {
            ServerBody::SessionUpdated(_) => {}
            other => panic!("session not archived: {other:?}"),
        }
        let archived = updated(client.request(archive(project)).await);
        assert_eq!(archived.archived, Archived::Yes);
        assert!(listed(&mut client, Archived::No).await.is_empty());
        project_not_found(client.request(archive(ProjectId::random().unwrap())).await);
        master.stop().await;
    })
    .await;
}

fn unarchive(project: ProjectId, revision: u32) -> ClientBody {
    ClientBody::UnarchiveProject(UnarchiveProject {
        project_id: project,
        expected_revision: revision,
        idempotency_key: key(),
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unarchiving_needs_an_archived_project_at_its_current_revision() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session_id = session(&master, &mut client).await;
        match client
            .request(ClientBody::ArchiveSession(ArchiveSession {
                session_id,
                idempotency_key: key(),
            }))
            .await
        {
            ServerBody::SessionUpdated(_) => {}
            other => panic!("session not archived: {other:?}"),
        }
        let [open]: [ProjectInfo; 1] = listed(&mut client, Archived::Yes).await.try_into().unwrap();
        let id = open.project_id;
        assert_eq!(
            precondition(client.request(unarchive(id, open.revision)).await),
            PreconditionCurrent::Revision(open.revision),
            "an open project is not unarchived"
        );
        let archived = updated(client.request(archive(id)).await);
        assert_eq!(
            precondition(client.request(unarchive(id, open.revision)).await),
            PreconditionCurrent::Revision(archived.revision)
        );
        project_not_found(
            client
                .request(unarchive(ProjectId::random().unwrap(), archived.revision))
                .await,
        );
        let zero = error(client.request(unarchive(id, 0)).await);
        assert_eq!(zero.code, ErrorCode::INVALID_REQUEST);
        assert!(listed(&mut client, Archived::No).await.is_empty());
        let body = UnarchiveProject {
            project_id: id,
            expected_revision: archived.revision,
            idempotency_key: key(),
        };
        let reopened = updated(client.request(ClientBody::UnarchiveProject(body)).await);
        assert_eq!(reopened.archived, Archived::No);
        assert_eq!(reopened.revision, archived.revision + 1);
        match client.request(ClientBody::UnarchiveProject(body)).await {
            ServerBody::ProjectUpdated(again) => {
                assert_eq!(again.replayed, Replayed::Yes);
                assert_eq!(again.project, reopened);
            }
            other => panic!("not replayed: {other:?}"),
        }
        assert_eq!(listed(&mut client, Archived::No).await, vec![reopened]);
        master.stop().await;
    })
    .await;
}
