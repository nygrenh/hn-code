//! Captured command environments of projects.
use crate::prelude::*;

use catalog::{
    ActiveEnvironment, CaptureFailure, CapturePhase, CaptureState, CapturedFacts, ClearEnvironment,
    EnvironmentConfig, EnvironmentInput, EnvironmentLabel, EnvironmentMessage, ProjectEnvironment,
    Revision, SaveEnvironment, ShellName, StalePolicy, VariableName,
};
use id_base::ProjectId;
use integrity_base::{EnvironmentIdentity, SourceIdentity};

use crate::{
    columns::{ActorColumns, actor_from, bytes_from, optional_actor_from, time_from},
    error::{conflict, corrupt},
    project::touch,
};

const ENTITY: CatalogEntity = CatalogEntity::Environment;
/// Separates paths and names, which hold no control characters.
const SEPARATOR: &str = "\n";

struct EnvironmentRow {
    project_id: Vec<u8>,
    revision: i64,
    shell: String,
    inputs: String,
    capture: String,
    capture_source: Option<Vec<u8>>,
    capture_at: Option<i64>,
    capture_by_kind: Option<String>,
    capture_by_device: Option<Vec<u8>>,
    capture_failure: Option<String>,
    capture_message: Option<String>,
    active_stale: Option<String>,
    activated_at: Option<i64>,
    activated_by_kind: Option<String>,
    activated_by_device: Option<Vec<u8>>,
    updated_at: i64,
}

struct CaptureRow {
    identity: Vec<u8>,
    source: Vec<u8>,
    shell: String,
    inputs: String,
    commit_name: String,
    system: String,
    variables: String,
    captured_at: i64,
}

impl TryFrom<CaptureRow> for CapturedFacts {
    type Error = catalog::Error;

    fn try_from(row: CaptureRow) -> StoreResult<Self> {
        let variables = parts(&row.variables)
            .map(VariableName::try_from)
            .collect::<Result<_, _>>()
            .stored(ENTITY, "variables")?;
        Ok(Self {
            identity: EnvironmentIdentity::from_bytes(bytes_from(
                row.identity,
                ENTITY,
                "identity",
            )?),
            source: SourceIdentity::from_bytes(bytes_from(row.source, ENTITY, "source")?),
            config: config_from(row.shell, &row.inputs)?,
            commit: EnvironmentLabel::try_from(row.commit_name).stored(ENTITY, "commit_name")?,
            system: EnvironmentLabel::try_from(row.system).stored(ENTITY, "system")?,
            variables,
            at: time_from(row.captured_at, ENTITY, "captured_at")?,
        })
    }
}

impl SqliteMasterStore {
    pub(crate) async fn save_environment(
        &self,
        command: SaveEnvironment,
    ) -> StoreResult<ProjectEnvironment> {
        let environment = command.environment;
        let mut tx = self.begin_write().await?;
        touch(&mut tx, environment.project_id, environment.updated_at).await?;
        remove(&mut tx, environment.project_id, command.expected).await?;
        insert(&mut tx, &environment).await?;
        for (role, facts) in [
            ("captured", environment.captured.as_ref()),
            (
                "active",
                environment.active.as_ref().map(|active| &active.facts),
            ),
        ] {
            if let Some(facts) = facts {
                insert_facts(&mut tx, environment.project_id, role, facts).await?;
            }
        }
        tx.commit().await.sql(ENTITY)?;
        Ok(environment)
    }

    pub(crate) async fn clear_environment(&self, command: ClearEnvironment) -> StoreResult<()> {
        let mut tx = self.begin_write().await?;
        touch(&mut tx, command.project_id, command.at).await?;
        remove(&mut tx, command.project_id, Some(command.expected)).await?;
        tx.commit().await.sql(ENTITY)
    }

    pub(crate) async fn list_environments(&self) -> StoreResult<Vec<ProjectEnvironment>> {
        let mut tx = self.begin_read().await?;
        let rows = sqlx::query_as!(
            EnvironmentRow,
            r#"SELECT project_id AS "project_id!", revision, shell, inputs, capture,
                 capture_source, capture_at, capture_by_kind, capture_by_device,
                 capture_failure, capture_message, active_stale, activated_at,
                 activated_by_kind, activated_by_device, updated_at
               FROM project_environments ORDER BY project_id"#
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?;
        let mut environments = Vec::with_capacity(rows.len());
        for row in rows {
            environments.push(read(&mut tx, row).await?);
        }
        Ok(environments)
    }
}

async fn read(conn: &mut SqliteConnection, row: EnvironmentRow) -> StoreResult<ProjectEnvironment> {
    let project_id = ProjectId::from_bytes(bytes_from(row.project_id, ENTITY, "project_id")?);
    let captured = facts(conn, project_id, "captured").await?;
    let active = facts(conn, project_id, "active").await?;
    let by = optional_actor_from(
        row.activated_by_kind.as_deref(),
        row.activated_by_device,
        ENTITY,
        "activated_by",
    )?;
    let active = match (active, row.active_stale.as_deref(), row.activated_at, by) {
        (None, None, None, None) => None,
        (Some(facts), Some(stale), Some(at), Some(by)) => Some(ActiveEnvironment {
            facts,
            stale: match stale {
                "refuse" => StalePolicy::Refuse,
                "accept" => StalePolicy::Accept,
                _ => return Err(corrupt(ENTITY, "active_stale")),
            },
            at: time_from(at, ENTITY, "activated_at")?,
            by,
        }),
        _ => return Err(corrupt(ENTITY, "active")),
    };
    let capture = match (row.capture.as_str(), row.capture_at) {
        ("idle", None) => CaptureState::Idle,
        ("running", Some(at)) => CaptureState::Running {
            source: SourceIdentity::from_bytes(bytes_from(
                row.capture_source
                    .ok_or_else(|| corrupt(ENTITY, "capture_source"))?,
                ENTITY,
                "capture_source",
            )?),
            at: time_from(at, ENTITY, "capture_at")?,
            by: actor_from(
                row.capture_by_kind.as_deref().unwrap_or_default(),
                row.capture_by_device,
                ENTITY,
                "capture_by",
            )?,
        },
        ("failed", Some(at)) => CaptureState::Failed {
            failure: CaptureFailure::ALL
                .iter()
                .copied()
                .find(|failure| Some(failure.as_str()) == row.capture_failure.as_deref())
                .ok_or_else(|| corrupt(ENTITY, "capture_failure"))?,
            message: EnvironmentMessage::try_from(row.capture_message.unwrap_or_default())
                .stored(ENTITY, "capture_message")?,
            at: time_from(at, ENTITY, "capture_at")?,
        },
        _ => return Err(corrupt(ENTITY, "capture")),
    };
    Ok(ProjectEnvironment {
        project_id,
        revision: Revision::try_from(row.revision).stored(ENTITY, "revision")?,
        config: config_from(row.shell, &row.inputs)?,
        captured,
        active,
        capture,
        updated_at: time_from(row.updated_at, ENTITY, "updated_at")?,
    })
}

async fn facts(
    conn: &mut SqliteConnection,
    project: ProjectId,
    role: &'static str,
) -> StoreResult<Option<CapturedFacts>> {
    let project = project.as_bytes().as_slice();
    sqlx::query_as!(
        CaptureRow,
        "SELECT identity, source, shell, inputs, commit_name, system, variables, captured_at
         FROM project_environment_captures WHERE project_id = ?1 AND role = ?2",
        project,
        role,
    )
    .fetch_optional(conn)
    .await
    .sql(ENTITY)?
    .map(CapturedFacts::try_from)
    .transpose()
}

/// Deletes the row at `expected`; `None` expects that there is none.
async fn remove(
    conn: &mut SqliteConnection,
    project: ProjectId,
    expected: Option<Revision>,
) -> StoreResult<()> {
    let project = project.as_bytes().as_slice();
    let stored = sqlx::query_scalar!(
        "SELECT revision FROM project_environments WHERE project_id = ?1",
        project,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?;
    if stored != expected.map(Revision::get) {
        return Err(conflict(
            ENTITY,
            "revision",
            "environment revision is stale",
        ));
    }
    sqlx::query!(
        "DELETE FROM project_environments WHERE project_id = ?1",
        project,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

async fn insert(conn: &mut SqliteConnection, environment: &ProjectEnvironment) -> StoreResult<()> {
    let project = environment.project_id.as_bytes().as_slice();
    let revision = environment.revision.get();
    let shell = environment.config.shell().as_str();
    let inputs = inputs_text(&environment.config);
    let (phase, source, capture_at, capture_by, failure, message) = match &environment.capture {
        CaptureState::Idle => (CapturePhase::Idle, None, None, None, None, None),
        CaptureState::Running { source, at, by } => (
            CapturePhase::Running,
            Some(source.as_bytes().to_vec()),
            Some(at.unix_millis()),
            Some(*by),
            None,
            None,
        ),
        CaptureState::Failed {
            failure,
            message,
            at,
        } => (
            CapturePhase::Failed,
            None,
            Some(at.unix_millis()),
            None,
            Some(failure.as_str()),
            Some(message.as_str()),
        ),
    };
    let phase = phase.as_str();
    let capture_by = ActorColumns::from(capture_by);
    let active = environment.active.as_ref();
    let stale = active.map(|active| match active.stale {
        StalePolicy::Refuse => "refuse",
        StalePolicy::Accept => "accept",
    });
    let activated_at = active.map(|active| active.at.unix_millis());
    let activated_by = ActorColumns::from(active.map(|active| active.by));
    let updated_at = environment.updated_at.unix_millis();
    sqlx::query!(
        "INSERT INTO project_environments (project_id, revision, shell, inputs, capture,
           capture_source, capture_at, capture_by_kind, capture_by_device, capture_failure,
           capture_message, active_stale, activated_at, activated_by_kind, activated_by_device,
           updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        project,
        revision,
        shell,
        inputs,
        phase,
        source,
        capture_at,
        capture_by.kind,
        capture_by.device,
        failure,
        message,
        stale,
        activated_at,
        activated_by.kind,
        activated_by.device,
        updated_at,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

async fn insert_facts(
    conn: &mut SqliteConnection,
    project: ProjectId,
    role: &'static str,
    facts: &CapturedFacts,
) -> StoreResult<()> {
    let project = project.as_bytes().as_slice();
    let identity = facts.identity.as_bytes().as_slice();
    let source = facts.source.as_bytes().as_slice();
    let shell = facts.config.shell().as_str();
    let inputs = inputs_text(&facts.config);
    let commit = facts.commit.as_str();
    let system = facts.system.as_str();
    let variables = facts
        .variables
        .iter()
        .map(VariableName::as_str)
        .collect::<Vec<_>>()
        .join(SEPARATOR);
    let at = facts.at.unix_millis();
    sqlx::query!(
        "INSERT INTO project_environment_captures (project_id, role, identity, source, shell,
           inputs, commit_name, system, variables, captured_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        project,
        role,
        identity,
        source,
        shell,
        inputs,
        commit,
        system,
        variables,
        at,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

fn inputs_text(config: &EnvironmentConfig) -> String {
    config
        .inputs()
        .iter()
        .map(EnvironmentInput::as_str)
        .collect::<Vec<_>>()
        .join(SEPARATOR)
}

fn config_from(shell: String, inputs: &str) -> StoreResult<EnvironmentConfig> {
    let shell = ShellName::try_from(shell).stored(ENTITY, "shell")?;
    parts(inputs)
        .map(EnvironmentInput::try_from)
        .collect::<Result<_, _>>()
        .and_then(|inputs| EnvironmentConfig::new(shell, inputs))
        .stored(ENTITY, "inputs")
}

fn parts(text: &str) -> impl Iterator<Item = &str> {
    text.split(SEPARATOR).filter(|part| !part.is_empty())
}
