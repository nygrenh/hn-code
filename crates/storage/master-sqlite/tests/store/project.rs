//! Projects: conflicts, revisions, archive and unarchive rules and read validation.
use catalog::{
    Actor, ArchiveProject, ArchivedFilter, BranchName, CatalogEntity, ErrorKind, MasterStore,
    Precondition, ProjectName, RepoPath, Revision, UnarchiveProject, UpdateProject,
};

use crate::support::{Fixture, at, kind_of, limit, project_id, register};

fn update(n: u8, revision: i64) -> UpdateProject {
    UpdateProject {
        project_id: project_id(n),
        expected_revision: Revision::try_from(revision).expect("revision"),
        name: Some(ProjectName::try_from("Renamed").expect("name")),
        default_branch: Some(BranchName::try_from("trunk").expect("branch")),
        at: at(50),
    }
}

fn archive(n: u8, offset: i64) -> ArchiveProject {
    ArchiveProject {
        project_id: project_id(n),
        by: Actor::Master,
        at: at(offset),
    }
}

fn unarchive(n: u8, revision: Revision) -> UnarchiveProject {
    UnarchiveProject {
        project_id: project_id(n),
        expected_revision: revision,
        at: at(80),
    }
}

fn conflict(field: &'static str) -> ErrorKind {
    ErrorKind::Conflict {
        entity: CatalogEntity::Project,
        field,
    }
}

#[tokio::test]
async fn registering_round_trips_every_field() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    let command = register(1);
    assert_eq!(project.project_id, command.project_id);
    assert_eq!(project.name, command.name);
    assert_eq!(project.slug, command.slug);
    assert_eq!(project.repo_path, command.repo_path);
    assert_eq!(project.default_branch, command.default_branch);
    assert_eq!(project.created_by, Actor::Master);
    assert_eq!(project.revision, Revision::MIN);
    assert!(project.archived.is_none());
    assert_eq!(
        fixture.store.get_project(project_id(1)).await.expect("get"),
        project
    );
}

#[tokio::test]
async fn repo_path_slug_and_id_conflicts_name_their_field() {
    let fixture = Fixture::new().await;
    fixture.project(1).await;

    let mut same_path = register(2);
    same_path.repo_path = register(1).repo_path;
    let mut same_slug = register(3);
    same_slug.slug = register(1).slug;
    let mut same_id = register(4);
    same_id.project_id = project_id(1);

    let mut same_name = register(5);
    same_name.name = register(1).name;

    let cases = [
        (same_path, "repo_path"),
        (same_slug, "slug"),
        (same_id, "project_id"),
        (same_name, "name"),
    ];
    for (command, field) in cases {
        assert_eq!(
            kind_of(
                fixture
                    .store
                    .register_project(command, fixture.write())
                    .await
            ),
            conflict(field)
        );
    }
}

#[tokio::test]
async fn registering_with_a_device_actor_needs_a_known_device() {
    let fixture = Fixture::new().await;
    let device = fixture.device(9).await;
    let mut command = register(1);
    command.by = Actor::Device(device.parts().device_id);
    let project = fixture
        .store
        .register_project(command, fixture.write())
        .await
        .expect("register");
    assert_eq!(project.created_by, Actor::Device(device.parts().device_id));

    let mut unknown = register(2);
    unknown.by = Actor::Device(id_base::DeviceId::from_bytes([200; 32]));
    assert!(matches!(
        kind_of(
            fixture
                .store
                .register_project(unknown, fixture.write())
                .await
        ),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Project,
            ..
        }
    ));
}

#[tokio::test]
async fn update_checks_the_revision_and_takes_a_new_seq() {
    let fixture = Fixture::new().await;
    let before = fixture.project(1).await;
    let updated = fixture
        .store
        .update_project(update(1, 1), fixture.write())
        .await
        .expect("update");
    assert_eq!(updated.name.as_str(), "Renamed");
    assert_eq!(updated.default_branch.as_str(), "trunk");
    assert_eq!(updated.slug, before.slug, "the slug is immutable");
    assert!(updated.change_seq > before.change_seq);
    assert!(updated.revision > before.revision);
    assert_eq!(
        fixture.store.get_project(project_id(1)).await.expect("get"),
        updated
    );

    assert_eq!(
        kind_of(
            fixture
                .store
                .update_project(update(1, 1), fixture.write())
                .await
        ),
        conflict("revision")
    );
    assert_eq!(
        kind_of(
            fixture
                .store
                .update_project(update(9, 1), fixture.write())
                .await
        ),
        ErrorKind::NotFound {
            entity: CatalogEntity::Project
        }
    );
}

#[tokio::test]
async fn renaming_to_a_taken_name_conflicts_on_name_and_keeps_the_row() {
    let fixture = Fixture::new().await;
    let before = fixture.project(1).await;
    fixture.project(2).await;
    let mut command = update(1, 1);
    command.name = Some(register(2).name);
    command.default_branch = None;
    assert_eq!(
        kind_of(fixture.store.update_project(command, fixture.write()).await),
        conflict("name")
    );
    assert_eq!(
        fixture.store.get_project(project_id(1)).await.expect("get"),
        before
    );
}

#[tokio::test]
async fn updating_an_archived_project_is_refused() {
    let fixture = Fixture::new().await;
    fixture.project(1).await;
    let archived = fixture
        .store
        .archive_project(archive(1, 60), fixture.write())
        .await
        .expect("archive");
    assert_eq!(
        kind_of(
            fixture
                .store
                .update_project(update(1, archived.revision.get()), fixture.write())
                .await
        ),
        ErrorKind::PreconditionFailed {
            reason: Precondition::ProjectArchived
        }
    );
    assert_eq!(
        fixture.store.get_project(project_id(1)).await.expect("get"),
        archived
    );
}

#[tokio::test]
async fn an_empty_update_is_invalid_and_bumps_nothing() {
    let fixture = Fixture::new().await;
    let before = fixture.project(1).await;
    let head = fixture.head().await;
    let mut command = update(1, 1);
    command.name = None;
    command.default_branch = None;
    assert_eq!(
        kind_of(fixture.store.update_project(command, fixture.write()).await),
        ErrorKind::Invalid { field: "update" }
    );
    assert_eq!(
        fixture.store.get_project(project_id(1)).await.expect("get"),
        before
    );
    assert_eq!(fixture.head().await, head, "no seq was taken");
}

#[tokio::test]
async fn find_and_list_follow_registration_and_the_archive_filter() {
    let fixture = Fixture::new().await;
    fixture.project(2).await;
    fixture.project(1).await;
    let found = fixture
        .store
        .find_project_by_repo_path(register(2).repo_path)
        .await
        .expect("find");
    assert_eq!(found.expect("project").project_id, project_id(2));
    let missing = RepoPath::try_from("/repo/none").expect("path");
    assert!(
        fixture
            .store
            .find_project_by_repo_path(missing)
            .await
            .expect("find")
            .is_none()
    );

    fixture
        .store
        .archive_project(archive(2, 60), fixture.write())
        .await
        .expect("archive");
    let all = fixture
        .store
        .list_projects(ArchivedFilter::Include, limit(8))
        .await
        .expect("list");
    let ids: Vec<_> = all.iter().map(|project| project.project_id).collect();
    assert_eq!(ids, [project_id(1), project_id(2)], "by registration time");
    let open = fixture
        .store
        .list_projects(ArchivedFilter::Exclude, limit(8))
        .await
        .expect("list");
    assert_eq!(open.len(), 1);
    assert_eq!(
        fixture
            .store
            .list_projects(ArchivedFilter::Include, limit(1))
            .await
            .expect("list")
            .len(),
        1
    );
}

#[tokio::test]
async fn archive_is_refused_while_sessions_are_not_archived() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    fixture.session(project.project_id, 5).await;
    fixture.creating(project.project_id, 6).await;
    assert_eq!(
        kind_of(
            fixture
                .store
                .archive_project(archive(1, 60), fixture.write())
                .await
        ),
        ErrorKind::PreconditionFailed {
            reason: Precondition::ActiveSessions { count: 2 }
        }
    );
}

#[tokio::test]
async fn repeating_an_archive_keeps_the_first_attribution_and_seq() {
    let fixture = Fixture::new().await;
    fixture.project(1).await;
    let first = fixture
        .store
        .archive_project(archive(1, 60), fixture.write())
        .await
        .expect("archive");
    let again = fixture
        .store
        .archive_project(archive(1, 70), fixture.write())
        .await
        .expect("repeat");
    assert_eq!(again, first);
}

#[tokio::test]
async fn unarchiving_reopens_the_project_under_its_revision() {
    let fixture = Fixture::new().await;
    let open = fixture.project(1).await;
    assert_eq!(
        kind_of(
            fixture
                .store
                .unarchive_project(unarchive(1, open.revision), fixture.write())
                .await
        ),
        ErrorKind::PreconditionFailed {
            reason: Precondition::ProjectOpen {
                current: open.revision
            }
        }
    );
    let archived = fixture
        .store
        .archive_project(archive(1, 60), fixture.write())
        .await
        .expect("archive");
    assert_eq!(
        kind_of(
            fixture
                .store
                .unarchive_project(unarchive(1, open.revision), fixture.write())
                .await
        ),
        conflict("revision")
    );
    assert_eq!(
        fixture.store.get_project(project_id(1)).await.expect("get"),
        archived
    );
    assert_eq!(
        kind_of(
            fixture
                .store
                .unarchive_project(unarchive(9, archived.revision), fixture.write())
                .await
        ),
        ErrorKind::NotFound {
            entity: CatalogEntity::Project
        }
    );
    let reopened = fixture
        .store
        .unarchive_project(unarchive(1, archived.revision), fixture.write())
        .await
        .expect("unarchive");
    assert!(reopened.archived.is_none());
    assert_eq!(reopened.updated_at, at(80));
    assert!(reopened.revision > archived.revision);
    assert!(reopened.change_seq > archived.change_seq);
    assert_eq!(
        fixture.store.get_project(project_id(1)).await.expect("get"),
        reopened
    );
}

#[tokio::test]
async fn an_archived_project_keeps_its_name_so_unarchiving_cannot_collide() {
    let fixture = Fixture::new().await;
    fixture.project(1).await;
    fixture
        .store
        .archive_project(archive(1, 60), fixture.write())
        .await
        .expect("archive");
    let mut same_name = register(2);
    same_name.name = register(1).name;
    assert_eq!(
        kind_of(
            fixture
                .store
                .register_project(same_name, fixture.write())
                .await
        ),
        conflict("name")
    );
}

#[tokio::test]
async fn a_stored_project_failing_domain_validation_is_corrupt() {
    let fixture = Fixture::new().await;
    fixture.project(1).await;
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE projects SET default_branch = 'bad' || char(0) || 'branch'")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert!(matches!(
        kind_of(fixture.store.get_project(project_id(1)).await),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Project,
            detail: "default_branch"
        }
    ));
}
