//! Registered projects.
use crate::prelude::*;

use catalog::{
    Archival, ArchiveProject, ArchivedFilter, CapturePhase, EnvironmentSummary, IdempotentWrite,
    PageLimit, Project, ProjectName, RegisterProject, RepoPath, Revision, UnarchiveProject,
    UpdateProject,
};
use id_base::ProjectId;
use integrity_base::EnvironmentIdentity;

use crate::{
    columns::{
        ActorColumns, actor_from, bytes_from, int_from, optional_actor_from, optional_time_from,
        time_from,
    },
    error::{corrupt, not_found},
    idempotency::record_write,
    master::take_seq,
    page::list_count,
};

const ENTITY: CatalogEntity = CatalogEntity::Project;

/// Generates a project select with `$tail` after the `FROM`.
macro_rules! select_projects {
    ($tail:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query_as!(
            ProjectRow,
            r#"SELECT p.project_id AS "project_id!", p.name, p.repo_path, p.created_by_kind,
                p.created_by_device, p.created_at, p.updated_at, p.revision, p.archived_at,
                p.archived_by_kind, p.archived_by_device, p.change_seq,
                e.revision AS "environment_revision?", e.capture AS "environment_capture?",
                c.identity AS "environment_captured?", a.identity AS "environment_active?"
               FROM projects p
               LEFT JOIN project_environments e ON e.project_id = p.project_id
               LEFT JOIN project_environment_captures c
                 ON c.project_id = p.project_id AND c.role = 'captured'
               LEFT JOIN project_environment_captures a
                 ON a.project_id = p.project_id AND a.role = 'active' "# + $tail
            $(, $arg)*
        )
    };
}

struct ProjectRow {
    archived_at: Option<i64>,
    archived_by_device: Option<Vec<u8>>,
    archived_by_kind: Option<String>,
    change_seq: i64,
    created_at: i64,
    created_by_device: Option<Vec<u8>>,
    created_by_kind: String,
    environment_active: Option<Vec<u8>>,
    environment_capture: Option<String>,
    environment_captured: Option<Vec<u8>>,
    environment_revision: Option<i64>,
    name: String,
    project_id: Vec<u8>,
    repo_path: String,
    revision: i64,
    updated_at: i64,
}

impl TryFrom<ProjectRow> for Project {
    type Error = catalog::Error;

    fn try_from(row: ProjectRow) -> StoreResult<Self> {
        let archived_by = optional_actor_from(
            row.archived_by_kind.as_deref(),
            row.archived_by_device,
            ENTITY,
            "archived_by",
        )?;
        let archived_at = optional_time_from(row.archived_at, ENTITY, "archived_at")?;
        let archived = match (archived_at, archived_by) {
            (Some(at), Some(by)) => Some(Archival { at, by }),
            (None, None) => None,
            _ => return Err(corrupt(ENTITY, "archived_at")),
        };
        let identity = |value: Option<Vec<u8>>| {
            value
                .map(|bytes| bytes_from(bytes, CatalogEntity::Environment, "identity"))
                .transpose()
                .map(|bytes| bytes.map(EnvironmentIdentity::from_bytes))
        };
        let environment = match row.environment_revision {
            None => None,
            Some(revision) => Some(EnvironmentSummary {
                revision: Revision::try_from(revision)
                    .stored(CatalogEntity::Environment, "revision")?,
                captured: identity(row.environment_captured)?,
                active: identity(row.environment_active)?,
                capture: CapturePhase::ALL
                    .iter()
                    .copied()
                    .find(|phase| Some(phase.as_str()) == row.environment_capture.as_deref())
                    .ok_or_else(|| corrupt(CatalogEntity::Environment, "capture"))?,
            }),
        };
        Ok(Self {
            project_id: ProjectId::from_bytes(bytes_from(row.project_id, ENTITY, "project_id")?),
            name: ProjectName::try_from(row.name).stored(ENTITY, "name")?,
            repo_path: RepoPath::try_from(row.repo_path).stored(ENTITY, "repo_path")?,
            created_by: actor_from(
                &row.created_by_kind,
                row.created_by_device,
                ENTITY,
                "created_by",
            )?,
            created_at: time_from(row.created_at, ENTITY, "created_at")?,
            updated_at: time_from(row.updated_at, ENTITY, "updated_at")?,
            revision: Revision::try_from(row.revision).stored(ENTITY, "revision")?,
            archived,
            environment,
            change_seq: ChangeSeq::try_from(row.change_seq).stored(ENTITY, "change_seq")?,
        })
    }
}

impl SqliteMasterStore {
    pub(crate) async fn archive_project(
        &self,
        command: ArchiveProject,
        write: IdempotentWrite,
    ) -> StoreResult<Project> {
        let mut tx = self.begin_write().await?;
        record_write(&mut tx, &write).await?;
        let mut project = load_required(&mut tx, command.project_id).await?;
        if project.archived.is_none() {
            let count = non_archived_sessions(&mut tx, command.project_id).await?;
            project.ensure_archivable(count)?;
            project.archived = Some(Archival {
                at: command.at,
                by: command.by,
            });
            project.updated_at = command.at;
            project.revision = project.revision.next()?;
            project.change_seq = take_seq(&mut tx).await?;
            store_changes(&mut tx, &project).await?;
        }
        tx.commit().await.sql(ENTITY)?;
        Ok(project)
    }

    pub(crate) async fn find_project_by_repo_path(
        &self,
        repo_path: RepoPath,
    ) -> StoreResult<Option<Project>> {
        let mut tx = self.begin_read().await?;
        let repo_path_arg = repo_path.as_str();
        select_projects!("WHERE p.repo_path = ?1", repo_path_arg)
            .fetch_optional(&mut *tx)
            .await
            .sql(ENTITY)?
            .map(Project::try_from)
            .transpose()
    }

    pub(crate) async fn get_project(&self, project_id: ProjectId) -> StoreResult<Project> {
        let mut tx = self.begin_read().await?;
        load_required(&mut tx, project_id).await
    }

    pub(crate) async fn list_projects(
        &self,
        archived: ArchivedFilter,
        limit: PageLimit,
    ) -> StoreResult<Vec<Project>> {
        let mut tx = self.begin_read().await?;
        let include = i64::from(archived == ArchivedFilter::Include);
        let count = list_count(limit);
        select_projects!(
            "WHERE ?1 OR p.archived_at IS NULL ORDER BY p.created_at, p.rowid LIMIT ?2",
            include,
            count,
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?
        .into_iter()
        .map(Project::try_from)
        .collect()
    }

    pub(crate) async fn register_project(
        &self,
        command: RegisterProject,
        write: IdempotentWrite,
    ) -> StoreResult<Project> {
        let mut tx = self.begin_write().await?;
        record_write(&mut tx, &write).await?;
        let seq = take_seq(&mut tx).await?.get();
        let created_by = ActorColumns::from(command.by);
        let at = command.at.unix_millis();
        let project_id_arg = command.project_id.as_bytes().as_slice();
        let name_arg = command.name.as_str();
        let repo_path_arg = command.repo_path.as_str();
        sqlx::query!(
            "INSERT INTO projects (project_id, name, repo_path, created_by_kind,
                created_by_device, created_at, updated_at, revision, change_seq)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, 1, ?7)",
            project_id_arg,
            name_arg,
            repo_path_arg,
            created_by.kind,
            created_by.device,
            at,
            seq,
        )
        .execute(&mut *tx)
        .await
        .sql_unique(
            ENTITY,
            &[
                ("projects.repo_path", "repo_path"),
                ("projects.name", "name"),
                ("projects.project_id", "project_id"),
            ],
        )?;
        let project = load_required(&mut tx, command.project_id).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(project)
    }

    pub(crate) async fn unarchive_project(
        &self,
        command: UnarchiveProject,
        write: IdempotentWrite,
    ) -> StoreResult<Project> {
        let mut tx = self.begin_write().await?;
        record_write(&mut tx, &write).await?;
        let mut project = load_required(&mut tx, command.project_id).await?;
        project.apply_unarchive(command)?;
        project.change_seq = take_seq(&mut tx).await?;
        store_changes(&mut tx, &project).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(project)
    }

    pub(crate) async fn update_project(
        &self,
        command: UpdateProject,
        write: IdempotentWrite,
    ) -> StoreResult<Project> {
        let mut tx = self.begin_write().await?;
        record_write(&mut tx, &write).await?;
        let mut project = load_required(&mut tx, command.project_id).await?;
        project.apply_update(command)?;
        project.change_seq = take_seq(&mut tx).await?;
        store_changes(&mut tx, &project).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(project)
    }
}

/// Reads project rows with `change_seq > after`, for the session-list feed.
pub(crate) async fn changed_after(
    conn: &mut SqliteConnection,
    after: i64,
    count: i64,
) -> StoreResult<Vec<Project>> {
    select_projects!(
        "WHERE p.change_seq > ?1 ORDER BY p.change_seq LIMIT ?2",
        after,
        count,
    )
    .fetch_all(conn)
    .await
    .sql(ENTITY)?
    .into_iter()
    .map(Project::try_from)
    .collect()
}

/// Reads a project.
pub(crate) async fn load_required(
    conn: &mut SqliteConnection,
    project_id: ProjectId,
) -> StoreResult<Project> {
    let project_id_arg = project_id.as_bytes().as_slice();
    select_projects!("WHERE p.project_id = ?1", project_id_arg)
        .fetch_optional(conn)
        .await
        .sql(ENTITY)?
        .ok_or_else(|| not_found(ENTITY))?
        .try_into()
}

async fn non_archived_sessions(
    conn: &mut SqliteConnection,
    project_id: ProjectId,
) -> StoreResult<u32> {
    let project_id_arg = project_id.as_bytes().as_slice();
    let count = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!: i64" FROM sessions
           WHERE project_id = ?1 AND lifecycle IN ('creating', 'active')"#,
        project_id_arg,
    )
    .fetch_one(conn)
    .await
    .sql(CatalogEntity::Session)?;
    int_from(count, CatalogEntity::Session, "project session count")
}

/// Gives the project a new feed position after its environment changed.
pub(crate) async fn touch(
    conn: &mut SqliteConnection,
    project_id: ProjectId,
    at: Timestamp,
) -> StoreResult<()> {
    let seq = take_seq(conn).await?.get();
    let at = at.unix_millis();
    let project_id = project_id.as_bytes().as_slice();
    let changed = sqlx::query!(
        "UPDATE projects SET change_seq = ?2, updated_at = MAX(updated_at, ?3)
         WHERE project_id = ?1",
        project_id,
        seq,
        at,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    if changed == 1 {
        Ok(())
    } else {
        Err(not_found(ENTITY))
    }
}

async fn store_changes(conn: &mut SqliteConnection, project: &Project) -> StoreResult<()> {
    let archival = project.archived;
    let archived_by = ActorColumns::from(archival.map(|archival| archival.by));
    let archived_at = archival.map(|archival| archival.at.unix_millis());
    let updated_at = project.updated_at.unix_millis();
    let revision = project.revision.get();
    let change_seq = project.change_seq.get();
    let project_id_arg = project.project_id.as_bytes().as_slice();
    let name_arg = project.name.as_str();
    sqlx::query!(
        "UPDATE projects SET name = ?2, updated_at = ?3, revision = ?4, archived_at = ?5,
            archived_by_kind = ?6, archived_by_device = ?7, change_seq = ?8
         WHERE project_id = ?1",
        project_id_arg,
        name_arg,
        updated_at,
        revision,
        archived_at,
        archived_by.kind,
        archived_by.device,
        change_seq,
    )
    .execute(conn)
    .await
    .sql_unique(ENTITY, &[("projects.name", "name")])?;
    Ok(())
}
