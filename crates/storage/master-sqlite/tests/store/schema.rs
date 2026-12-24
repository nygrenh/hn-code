//! One violating insert per CHECK, plus the UNIQUE and FK backstops. The DDL has no
//! triggers. Each base row inserts cleanly, so every failure comes from its one change.
use catalog::MasterStore;
use sqlx::SqliteConnection;
use storage_base::SqliteDb;

use crate::support::{Fixture, new_master};

const SQLITE_CONSTRAINT_CHECK: &str = "275";
const SQLITE_CONSTRAINT_FOREIGNKEY: &str = "787";
const SQLITE_CONSTRAINT_UNIQUE: &str = "2067";
const SQLITE_CONSTRAINT_PRIMARYKEY: &str = "1555";
const SQLITE_CONSTRAINT_TRIGGER: &str = "1811";

/// Generates the case loop of one table.
macro_rules! assert_violations {
    ($db:expr, $base:expr, [ $( $case:literal => |$row:ident| $change:expr ),+ $(,)? ]) => {{
        let base = $base;
        let mut tx = $db.pool().begin().await.expect("begin");
        base.insert(&mut tx).await.expect("the base row must insert");
        tx.rollback().await.expect("rollback");
        let mut conn = $db.pool().acquire().await.expect("connection");
        $(
            let mut $row = base.clone();
            $change;
            assert_code($row.insert(&mut conn).await, SQLITE_CONSTRAINT_CHECK, $case);
        )+
    }};
}

#[derive(Clone)]
struct MasterRow {
    singleton: i64,
    master_id: Vec<u8>,
    static_pub: Vec<u8>,
    alias: String,
    backend: String,
    display_name: String,
    created_at: i64,
    boot_epoch: i64,
    next_change_seq: i64,
    floor: i64,
}

#[derive(Clone)]
struct ProjectRow {
    id: Vec<u8>,
    name: String,
    repo_path: String,
    created_kind: String,
    created_device: Option<Vec<u8>>,
    created_at: i64,
    updated_at: i64,
    revision: i64,
    archived_at: Option<i64>,
    archived_kind: Option<String>,
    archived_device: Option<Vec<u8>>,
    seq: i64,
}

#[derive(Clone)]
struct DeviceRow {
    id: Vec<u8>,
    static_pub: Vec<u8>,
    name: String,
    kind: String,
    paired_at: i64,
    last_seen_at: Option<i64>,
    revoked_at: Option<i64>,
    revoked_kind: Option<String>,
    revoked_device: Option<Vec<u8>>,
    seq: i64,
}

#[derive(Clone)]
struct InviteRow {
    id: Vec<u8>,
    salt: Vec<u8>,
    hash: Vec<u8>,
    label: String,
    created_kind: String,
    created_device: Option<Vec<u8>>,
    created_at: i64,
    expires_at: i64,
    attempts: i64,
    state: String,
    used_at: Option<i64>,
    used_device: Option<Vec<u8>>,
}

#[derive(Clone)]
struct ServerRow {
    address: String,
    requests: Option<i64>,
    order: String,
    first_token: i64,
    revision: i64,
}

#[derive(Clone)]
struct ProfileRow {
    id: Vec<u8>,
    name: String,
    provider: String,
    model: String,
    base_url: Option<String>,
    server: String,
    max_output: Option<i64>,
    context_window: Option<i64>,
    window_source: Option<String>,
    temperature: Option<i64>,
    reasoning_mode: String,
    effort: Option<String>,
    budget: Option<i64>,
    hidden: i64,
    credential: Option<String>,
    secret_state: String,
    created_kind: String,
    created_device: Option<Vec<u8>>,
    created_at: i64,
    updated_kind: String,
    updated_device: Option<Vec<u8>>,
    updated_at: i64,
    revision: i64,
    seq: i64,
}

#[derive(Clone)]
struct SessionRow {
    id: Vec<u8>,
    project: Vec<u8>,
    lifecycle: String,
    availability: String,
    availability_reason: Option<String>,
    title: String,
    title_source: String,
    status: String,
    error_reason: Option<String>,
    mode: String,
    default_profile: Option<Vec<u8>>,
    queued: i64,
    pending_approval: Option<Vec<u8>>,
    pending_choice: Option<Vec<u8>>,
    attention_kind: String,
    attention_turn: Option<Vec<u8>>,
    attention_at: Option<i64>,
    attention_seq: Option<i64>,
    attention_approval: Option<Vec<u8>>,
    attention_choice: Option<Vec<u8>>,
    attention_plan: Option<Vec<u8>>,
    attention_detail: Option<Vec<u8>>,
    resolved_approval: Option<Vec<u8>>,
    resolved_outcome: Option<String>,
    resolved_choice: Option<Vec<u8>>,
    resolved_plan: Option<Vec<u8>>,
    pending_approvals: i64,
    last_activity_at: i64,
    indexed: i64,
    version: i64,
    created_kind: String,
    created_device: Option<Vec<u8>>,
    created_at: i64,
    archived_at: Option<i64>,
    archived_kind: Option<String>,
    archived_device: Option<Vec<u8>>,
    delete_at: Option<i64>,
    deleted_kind: Option<String>,
    deleted_device: Option<Vec<u8>>,
    seq: i64,
}

#[derive(Clone)]
struct TombstoneRow {
    seq: i64,
    scope: String,
    entity: Vec<u8>,
    removed_at: i64,
    removed_kind: String,
    removed_device: Option<Vec<u8>>,
}

#[derive(Clone)]
struct IdempotencyRow {
    actor: Vec<u8>,
    key: Vec<u8>,
    kind: String,
    digest: Vec<u8>,
    state: String,
    result: Option<Vec<u8>>,
    pending_session: Option<Vec<u8>>,
    created_at: i64,
    completed_at: Option<i64>,
}

impl MasterRow {
    fn base() -> Self {
        Self {
            singleton: 1,
            master_id: vec![1; 32],
            static_pub: vec![1; 32],
            alias: "master-identity".to_owned(),
            backend: "file".to_owned(),
            display_name: "master".to_owned(),
            created_at: 0,
            boot_epoch: 0,
            next_change_seq: 1,
            floor: 0,
        }
    }

    async fn insert(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO master_metadata (singleton, master_id, master_static_pub, identity_alias,
                key_store_backend, display_name, created_at, boot_epoch, next_change_seq,
                tombstone_floor)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            self.singleton,
            self.master_id,
            self.static_pub,
            self.alias,
            self.backend,
            self.display_name,
            self.created_at,
            self.boot_epoch,
            self.next_change_seq,
            self.floor,
        )
        .execute(conn)
        .await
        .map(|_| ())
    }
}

impl ProjectRow {
    fn base() -> Self {
        Self {
            id: vec![1; 16],
            name: "name".to_owned(),
            repo_path: "/repo".to_owned(),
            created_kind: "master".to_owned(),
            created_device: None,
            created_at: 0,
            updated_at: 0,
            revision: 1,
            archived_at: None,
            archived_kind: None,
            archived_device: None,
            seq: 1,
        }
    }

    async fn insert(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO projects (project_id, name, repo_path, created_by_kind, created_by_device,
                created_at, updated_at, revision, archived_at, archived_by_kind,
                archived_by_device, change_seq)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            self.id,
            self.name,
            self.repo_path,
            self.created_kind,
            self.created_device,
            self.created_at,
            self.updated_at,
            self.revision,
            self.archived_at,
            self.archived_kind,
            self.archived_device,
            self.seq,
        )
        .execute(conn)
        .await
        .map(|_| ())
    }
}

impl DeviceRow {
    fn base() -> Self {
        Self {
            id: vec![1; 32],
            static_pub: vec![1; 32],
            name: "device".to_owned(),
            kind: "cli".to_owned(),
            paired_at: 0,
            last_seen_at: None,
            revoked_at: None,
            revoked_kind: None,
            revoked_device: None,
            seq: 1,
        }
    }

    async fn insert(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO devices (device_id, static_pub, name, kind, paired_at, last_seen_at,
                revoked_at, revoked_by_kind, revoked_by_device, change_seq)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            self.id,
            self.static_pub,
            self.name,
            self.kind,
            self.paired_at,
            self.last_seen_at,
            self.revoked_at,
            self.revoked_kind,
            self.revoked_device,
            self.seq,
        )
        .execute(conn)
        .await
        .map(|_| ())
    }
}

impl InviteRow {
    fn base() -> Self {
        Self {
            id: vec![1; 16],
            salt: vec![1; 16],
            hash: vec![1; 32],
            label: String::new(),
            created_kind: "master".to_owned(),
            created_device: None,
            created_at: 0,
            expires_at: 900_000,
            attempts: 5,
            state: "open".to_owned(),
            used_at: None,
            used_device: None,
        }
    }

    async fn insert(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO invites (invite_id, code_salt, code_hash, label, created_by_kind,
                created_by_device, created_at, expires_at, attempts_left, state, used_at,
                used_by_device)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            self.id,
            self.salt,
            self.hash,
            self.label,
            self.created_kind,
            self.created_device,
            self.created_at,
            self.expires_at,
            self.attempts,
            self.state,
            self.used_at,
            self.used_device,
        )
        .execute(conn)
        .await
        .map(|_| ())
    }
}

impl ServerRow {
    fn base() -> Self {
        Self {
            address: "https://host.example".to_owned(),
            requests: Some(1),
            order: "to_end".to_owned(),
            first_token: 60,
            revision: 1,
        }
    }

    async fn insert(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO model_servers (address, requests_at_once, queue_order, first_token_secs,
                revision)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            self.address,
            self.requests,
            self.order,
            self.first_token,
            self.revision,
        )
        .execute(conn)
        .await
        .map(|_| ())
    }
}

impl ProfileRow {
    fn base() -> Self {
        Self {
            id: vec![1; 16],
            name: "profile".to_owned(),
            provider: "openai".to_owned(),
            model: "gpt".to_owned(),
            base_url: None,
            server: "https://api.openai.com".to_owned(),
            max_output: None,
            context_window: None,
            window_source: None,
            temperature: None,
            reasoning_mode: "default".to_owned(),
            effort: None,
            budget: None,
            hidden: 0,
            credential: None,
            secret_state: "none".to_owned(),
            created_kind: "master".to_owned(),
            created_device: None,
            created_at: 0,
            updated_kind: "master".to_owned(),
            updated_device: None,
            updated_at: 0,
            revision: 1,
            seq: 1,
        }
    }

    async fn insert(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT OR IGNORE INTO model_servers (address, queue_order, first_token_secs, revision)
             VALUES (?1, 'to_end', 60, 1)",
            self.server,
        )
        .execute(&mut *conn)
        .await?;
        sqlx::query!(
            "INSERT INTO model_profiles (profile_id, name, provider_kind, model, base_url,
                max_output_tokens, context_window_tokens, temperature_milli, reasoning_mode,
                reasoning_effort, reasoning_budget, reasoning_hidden, credential_ref,
                secret_state, created_by_kind, created_by_device, created_at, updated_by_kind,
                updated_by_device, updated_at, revision, change_seq, context_window_source,
                server_address)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                ?18, ?19, ?20, ?21, ?22, ?23, ?24)",
            self.id,
            self.name,
            self.provider,
            self.model,
            self.base_url,
            self.max_output,
            self.context_window,
            self.temperature,
            self.reasoning_mode,
            self.effort,
            self.budget,
            self.hidden,
            self.credential,
            self.secret_state,
            self.created_kind,
            self.created_device,
            self.created_at,
            self.updated_kind,
            self.updated_device,
            self.updated_at,
            self.revision,
            self.seq,
            self.window_source,
            self.server,
        )
        .execute(conn)
        .await
        .map(|_| ())
    }
}

impl SessionRow {
    fn base(project: Vec<u8>) -> Self {
        Self {
            id: vec![1; 16],
            project,
            lifecycle: "active".to_owned(),
            availability: "ok".to_owned(),
            availability_reason: None,
            title: String::new(),
            title_source: "none".to_owned(),
            status: "idle".to_owned(),
            error_reason: None,
            mode: "agent".to_owned(),
            default_profile: None,
            queued: 0,
            pending_approval: None,
            pending_choice: None,
            attention_kind: "none".to_owned(),
            attention_turn: None,
            attention_at: None,
            attention_seq: None,
            attention_approval: None,
            attention_choice: None,
            attention_plan: None,
            attention_detail: None,
            resolved_approval: None,
            resolved_outcome: None,
            resolved_choice: None,
            resolved_plan: None,
            pending_approvals: 0,
            last_activity_at: 0,
            indexed: 1,
            version: 1,
            created_kind: "master".to_owned(),
            created_device: None,
            created_at: 0,
            archived_at: None,
            archived_kind: None,
            archived_device: None,
            delete_at: None,
            deleted_kind: None,
            deleted_device: None,
            seq: 100,
        }
    }

    async fn insert(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO sessions (session_id, project_id, lifecycle, availability,
                availability_reason, title, title_source, status, error_reason, mode,
                default_profile_id, queued_count, pending_approval_id, attention_kind,
                attention_turn_id, attention_at, attention_seq, attention_approval_id,
                attention_detail, last_resolved_approval_id, last_resolved_outcome,
                pending_approvals, last_activity_at, indexed_through_seq, summary_version,
                created_by_kind, created_by_device, created_at, archived_at, archived_by_kind,
                archived_by_device, delete_requested_at, deleted_by_kind, deleted_by_device,
                change_seq, pending_choice_id, attention_choice_id, attention_plan_id,
                last_resolved_choice_id, last_resolved_plan_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33,
                ?34, ?35, ?36, ?37, ?38, ?39, ?40)",
            self.id,
            self.project,
            self.lifecycle,
            self.availability,
            self.availability_reason,
            self.title,
            self.title_source,
            self.status,
            self.error_reason,
            self.mode,
            self.default_profile,
            self.queued,
            self.pending_approval,
            self.attention_kind,
            self.attention_turn,
            self.attention_at,
            self.attention_seq,
            self.attention_approval,
            self.attention_detail,
            self.resolved_approval,
            self.resolved_outcome,
            self.pending_approvals,
            self.last_activity_at,
            self.indexed,
            self.version,
            self.created_kind,
            self.created_device,
            self.created_at,
            self.archived_at,
            self.archived_kind,
            self.archived_device,
            self.delete_at,
            self.deleted_kind,
            self.deleted_device,
            self.seq,
            self.pending_choice,
            self.attention_choice,
            self.attention_plan,
            self.resolved_choice,
            self.resolved_plan,
        )
        .execute(conn)
        .await
        .map(|_| ())
    }
}

impl TombstoneRow {
    fn base() -> Self {
        Self {
            seq: 1,
            scope: "session".to_owned(),
            entity: vec![1; 16],
            removed_at: 0,
            removed_kind: "master".to_owned(),
            removed_device: None,
        }
    }

    async fn insert(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO catalog_tombstones (change_seq, scope, entity_id, removed_at,
                removed_by_kind, removed_by_device)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            self.seq,
            self.scope,
            self.entity,
            self.removed_at,
            self.removed_kind,
            self.removed_device,
        )
        .execute(conn)
        .await
        .map(|_| ())
    }
}

impl IdempotencyRow {
    fn base() -> Self {
        Self {
            actor: vec![1; 32],
            key: vec![1; 16],
            kind: "command".to_owned(),
            digest: vec![1; 32],
            state: "done".to_owned(),
            result: Some(vec![1]),
            pending_session: None,
            created_at: 0,
            completed_at: Some(0),
        }
    }

    async fn insert(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO master_idempotency (actor_key, idempotency_key, command_kind,
                command_digest, state, result, pending_session_id, created_at, completed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            self.actor,
            self.key,
            self.kind,
            self.digest,
            self.state,
            self.result,
            self.pending_session,
            self.created_at,
            self.completed_at,
        )
        .execute(conn)
        .await
        .map(|_| ())
    }
}

#[track_caller]
fn assert_code(result: Result<(), sqlx::Error>, code: &str, case: &str) {
    match result {
        Ok(()) => panic!("{case}: the insert must be refused"),
        Err(sqlx::Error::Database(database)) => assert_eq!(
            database.code().as_deref(),
            Some(code),
            "{case}: {}",
            database.message()
        ),
        Err(other) => panic!("{case}: unexpected error {other:?}"),
    }
}

async fn raw(fixture: &Fixture) -> SqliteDb {
    fixture.raw().await
}

fn some_text(text: &str) -> Option<String> {
    Some(text.to_owned())
}

#[tokio::test]
async fn master_metadata_checks_refuse_each_violation() {
    let fixture = Fixture::empty().await;
    let db = raw(&fixture).await;
    assert_violations!(db, MasterRow::base(), [
        "singleton" => |row| row.singleton = 2,
        "master_id length" => |row| row.master_id = vec![1; 31],
        "static_pub length" => |row| row.static_pub = vec![1; 33],
        "identity alias" => |row| row.alias = "other".to_owned(),
        "backend" => |row| row.backend = "cloud".to_owned(),
        "empty display name" => |row| row.display_name = String::new(),
        "long display name" => |row| row.display_name = "x".repeat(65),
        "created_at" => |row| row.created_at = -1,
        "boot_epoch" => |row| row.boot_epoch = -1,
        "next_change_seq" => |row| row.next_change_seq = 0,
        "tombstone_floor" => |row| row.floor = -1,
    ]);
}

#[tokio::test]
async fn project_checks_refuse_each_violation() {
    let fixture = Fixture::empty().await;
    let db = raw(&fixture).await;
    assert_violations!(db, ProjectRow::base(), [
        "id length" => |row| row.id = vec![1; 15],
        "empty name" => |row| row.name = String::new(),
        "long name" => |row| row.name = "x".repeat(129),
        "short path" => |row| row.repo_path = "/".to_owned(),
        "long path" => |row| row.repo_path = format!("/{}", "x".repeat(4096)),
        "relative path" => |row| row.repo_path = "repo/x".to_owned(),
        "created kind" => |row| row.created_kind = "robot".to_owned(),
        "created device length" => |row| {
            row.created_kind = "device".to_owned();
            row.created_device = Some(vec![1; 31]);
        },
        "device actor without id" => |row| row.created_kind = "device".to_owned(),
        "master actor with id" => |row| row.created_device = Some(vec![1; 32]),
        "created_at" => |row| row.created_at = -1,
        "updated_at" => |row| row.updated_at = -1,
        "revision" => |row| row.revision = 0,
        "archived_at" => |row| {
            row.archived_at = Some(-1);
            row.archived_kind = some_text("master");
        },
        "archived kind" => |row| {
            row.archived_at = Some(1);
            row.archived_kind = some_text("robot");
        },
        "archived device length" => |row| {
            row.archived_at = Some(1);
            row.archived_kind = some_text("device");
            row.archived_device = Some(vec![1; 31]);
        },
        "archived device without kind" => |row| {
            row.archived_at = Some(1);
            row.archived_kind = some_text("master");
            row.archived_device = Some(vec![1; 32]);
        },
        "archived_at without actor" => |row| row.archived_at = Some(1),
        "archived actor without time" => |row| row.archived_kind = some_text("master"),
    ]);
}

#[tokio::test]
async fn device_checks_refuse_each_violation() {
    let fixture = Fixture::empty().await;
    let db = raw(&fixture).await;
    assert_violations!(db, DeviceRow::base(), [
        "id length" => |row| row.id = vec![1; 31],
        "static_pub length" => |row| row.static_pub = vec![1; 33],
        "empty name" => |row| row.name = String::new(),
        "long name" => |row| row.name = "x".repeat(65),
        "kind" => |row| row.kind = "watch".to_owned(),
        "paired_at" => |row| row.paired_at = -1,
        "last_seen_at" => |row| row.last_seen_at = Some(-1),
        "revoked_at" => |row| {
            row.revoked_at = Some(-1);
            row.revoked_kind = some_text("master");
        },
        "revoked kind" => |row| {
            row.revoked_at = Some(1);
            row.revoked_kind = some_text("robot");
        },
        "revoked device length" => |row| {
            row.revoked_at = Some(1);
            row.revoked_kind = some_text("device");
            row.revoked_device = Some(vec![1; 31]);
        },
        "device actor without id" => |row| {
            row.revoked_at = Some(1);
            row.revoked_kind = some_text("device");
        },
        "revoked_at without actor" => |row| row.revoked_at = Some(1),
        "revoked actor without time" => |row| row.revoked_kind = some_text("master"),
    ]);
}

#[tokio::test]
async fn invite_checks_refuse_each_violation() {
    let fixture = Fixture::empty().await;
    let db = raw(&fixture).await;
    assert_violations!(db, InviteRow::base(), [
        "id length" => |row| row.id = vec![1; 15],
        "salt length" => |row| row.salt = vec![1; 15],
        "hash length" => |row| row.hash = vec![1; 31],
        "label length" => |row| row.label = "x".repeat(65),
        "created kind" => |row| row.created_kind = "robot".to_owned(),
        "created device length" => |row| {
            row.created_kind = "device".to_owned();
            row.created_device = Some(vec![1; 31]);
        },
        "device actor without id" => |row| row.created_kind = "device".to_owned(),
        "created_at" => |row| {
            row.created_at = -1;
            row.expires_at = 1;
        },
        "expires before creation" => |row| row.expires_at = 0,
        "lifetime above the window" => |row| row.expires_at = 900_001,
        "attempts below zero" => |row| row.attempts = -1,
        "attempts above five" => |row| row.attempts = 6,
        "state" => |row| row.state = "expired".to_owned(),
        "used_at" => |row| {
            row.state = "used".to_owned();
            row.used_at = Some(-1);
            row.used_device = Some(vec![1; 32]);
        },
        "used without time" => |row| {
            row.state = "used".to_owned();
            row.used_device = Some(vec![1; 32]);
        },
        "used without device" => |row| {
            row.state = "used".to_owned();
            row.used_at = Some(1);
        },
        "time without used" => |row| row.used_at = Some(1),
        "device without used" => |row| row.used_device = Some(vec![1; 32]),
        "exhausted with attempts" => |row| row.state = "exhausted".to_owned(),
    ]);
}

#[tokio::test]
async fn model_server_checks_refuse_each_violation() {
    let fixture = Fixture::empty().await;
    let db = raw(&fixture).await;
    assert_violations!(db, ServerRow::base(), [
        "scheme" => |row| row.address = "ftp://host".to_owned(),
        "no host" => |row| row.address = "https://".to_owned(),
        "long address" => |row| row.address = format!("https://{}", "x".repeat(260)),
        "requests below" => |row| row.requests = Some(0),
        "requests above" => |row| row.requests = Some(65_536),
        "order" => |row| row.order = "random".to_owned(),
        "first token below" => |row| row.first_token = 0,
        "first token above" => |row| row.first_token = 86_401,
        "revision" => |row| row.revision = 0,
    ]);
}

#[tokio::test]
async fn profile_checks_refuse_each_violation() {
    let fixture = Fixture::empty().await;
    let db = raw(&fixture).await;
    assert_violations!(db, ProfileRow::base(), [
        "id length" => |row| row.id = vec![1; 15],
        "empty name" => |row| row.name = String::new(),
        "long name" => |row| row.name = "x".repeat(65),
        "unknown provider" => |row| row.provider = "anthropic".to_owned(),
        "empty model" => |row| row.model = String::new(),
        "long model" => |row| row.model = "x".repeat(129),
        "url scheme" => |row| row.base_url = some_text("ftp://host"),
        "long url" => |row| row.base_url = Some(format!("https://{}", "x".repeat(2041))),
        "max output below" => |row| row.max_output = Some(0),
        "max output above" => |row| row.max_output = Some(1_048_577),
        "context window below" => |row| {
            row.context_window = Some(0);
            row.window_source = some_text("user");
        },
        "context window above" => |row| {
            row.context_window = Some(16_777_217);
            row.window_source = some_text("user");
        },
        "context window source" => |row| {
            row.context_window = Some(8_192);
            row.window_source = some_text("guess");
        },
        "context window without source" => |row| row.context_window = Some(8_192),
        "source without context window" => |row| row.window_source = some_text("user"),
        "temperature below" => |row| row.temperature = Some(-1),
        "temperature above" => |row| row.temperature = Some(2001),
        "reasoning mode" => |row| row.reasoning_mode = "think".to_owned(),
        "effort" => |row| {
            row.reasoning_mode = "effort".to_owned();
            row.effort = some_text("extreme");
        },
        "effort mode without effort" => |row| row.reasoning_mode = "effort".to_owned(),
        "effort outside effort mode" => |row| row.effort = some_text("low"),
        "budget below" => |row| {
            row.reasoning_mode = "budget".to_owned();
            row.budget = Some(0);
        },
        "budget above" => |row| {
            row.reasoning_mode = "budget".to_owned();
            row.budget = Some(1_048_577);
        },
        "budget mode without budget" => |row| row.reasoning_mode = "budget".to_owned(),
        "budget outside budget mode" => |row| row.budget = Some(64),
        "hidden" => |row| row.hidden = 2,
        "credential prefix" => |row| {
            row.credential = some_text("master-identity");
            row.secret_state = "set".to_owned();
        },
        "secret state" => |row| row.secret_state = "maybe".to_owned(),
        "set without credential" => |row| row.secret_state = "set".to_owned(),
        "credential without set" => |row| row.credential = some_text("provider-x"),
        "created kind" => |row| row.created_kind = "robot".to_owned(),
        "created device length" => |row| {
            row.created_kind = "device".to_owned();
            row.created_device = Some(vec![1; 31]);
        },
        "created device without id" => |row| row.created_kind = "device".to_owned(),
        "created_at" => |row| row.created_at = -1,
        "updated kind" => |row| row.updated_kind = "robot".to_owned(),
        "updated device length" => |row| {
            row.updated_kind = "device".to_owned();
            row.updated_device = Some(vec![1; 31]);
        },
        "updated device without id" => |row| row.updated_kind = "device".to_owned(),
        "updated_at" => |row| row.updated_at = -1,
        "revision" => |row| row.revision = 0,
    ]);
}

#[tokio::test]
async fn session_summary_checks_refuse_each_violation() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    let db = raw(&fixture).await;
    let base = SessionRow::base(project.project_id.as_bytes().to_vec());
    assert_violations!(db, base, [
        "id length" => |row| row.id = vec![1; 15],
        "lifecycle" => |row| row.lifecycle = "gone".to_owned(),
        "availability" => |row| {
            row.availability = "lost".to_owned();
            row.availability_reason = some_text("why");
        },
        "reason length" => |row| {
            row.availability = "missing".to_owned();
            row.availability_reason = Some("x".repeat(257));
        },
        "ok with reason" => |row| row.availability_reason = some_text("why"),
        "missing without reason" => |row| row.availability = "missing".to_owned(),
        "title length" => |row| row.title = "x".repeat(201),
        "title source" => |row| row.title_source = "guess".to_owned(),
        "status" => |row| row.status = "sleeping".to_owned(),
        "error reason value" => |row| {
            row.status = "error".to_owned();
            row.error_reason = some_text("oops");
        },
        "error without reason" => |row| row.status = "error".to_owned(),
        "reason without error" => |row| row.error_reason = some_text("failed"),
        "mode" => |row| row.mode = "yolo".to_owned(),
        "default profile length" => |row| row.default_profile = Some(vec![1; 15]),
        "queued below" => |row| row.queued = -1,
        "queued above" => |row| row.queued = 257,
        "pending approval length" => |row| {
            row.status = "awaiting_approval".to_owned();
            row.pending_approval = Some(vec![1; 15]);
        },
        "awaiting without approval" => |row| row.status = "awaiting_approval".to_owned(),
        "approval without awaiting" => |row| row.pending_approval = Some(vec![1; 16]),
        "awaiting without a choice" => |row| row.status = "awaiting_choice".to_owned(),
        "choice without awaiting" => |row| row.pending_choice = Some(vec![1; 16]),
        "pending choice length" => |row| {
            row.status = "awaiting_choice".to_owned();
            row.pending_choice = Some(vec![1; 15]);
        },
        "pending approvals below" => |row| row.pending_approvals = -1,
        "pending approvals above" => |row| row.pending_approvals = 4_294_967_296,
        "last_activity_at" => |row| row.last_activity_at = -1,
        "indexed through" => |row| row.indexed = 0,
        "summary version" => |row| row.version = 0,
    ]);
}

#[tokio::test]
async fn session_attention_checks_refuse_each_violation() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    let db = raw(&fixture).await;
    let base = SessionRow::base(project.project_id.as_bytes().to_vec());
    assert_violations!(db, base, [
        "attention kind" => |row| {
            row.attention_kind = "panic".to_owned();
            row.attention_seq = Some(1);
        },
        "turn length" => |row| row.attention_turn = Some(vec![1; 15]),
        "attention_at" => |row| row.attention_at = Some(-1),
        "attention approval length" => |row| row.attention_approval = Some(vec![1; 15]),
        "detail length" => |row| row.attention_detail = Some(vec![1; 1025]),
        "resolved approval length" => |row| row.resolved_approval = Some(vec![1; 15]),
        "resolved outcome" => |row| row.resolved_outcome = some_text("shrug"),
        "cleared attention with a seq and no resolution" => |row| row.attention_seq = Some(1),
        "choice attention without a choice" => |row| {
            row.attention_kind = "awaiting_choice".to_owned();
            row.attention_seq = Some(1);
        },
        "choice without its attention" => |row| row.attention_choice = Some(vec![1; 16]),
        "plan attention without a plan" => |row| {
            row.attention_kind = "plan_ready".to_owned();
            row.attention_seq = Some(1);
        },
        "plan without its attention" => |row| row.attention_plan = Some(vec![1; 16]),
        "resolved choice length" => |row| row.resolved_choice = Some(vec![1; 15]),
        "resolved plan length" => |row| row.resolved_plan = Some(vec![1; 15]),
        "kind without a seq" => |row| row.attention_kind = "turn_finished".to_owned(),
    ]);
}

type SessionChange = fn(&mut SessionRow);

/// Inserts the base session with one change, and removes it again.
async fn accept_session(fixture: &Fixture, case: &str, change: impl FnOnce(&mut SessionRow)) {
    let project = fixture.project(1).await;
    let db = raw(fixture).await;
    let mut row = SessionRow::base(project.project_id.as_bytes().to_vec());
    change(&mut row);
    let mut tx = db.pool().begin().await.expect("begin");
    row.insert(&mut tx).await.expect(case);
    tx.rollback().await.expect("rollback");
}

#[tokio::test]
async fn cleared_attention_with_a_resolution_is_accepted() {
    let changes: [(&str, SessionChange); 3] = [
        ("approval", |row| {
            row.resolved_approval = Some(vec![1; 16]);
            row.resolved_outcome = some_text("approved");
        }),
        ("choice", |row| row.resolved_choice = Some(vec![1; 16])),
        ("plan", |row| row.resolved_plan = Some(vec![1; 16])),
    ];
    for (case, change) in changes {
        let fixture = Fixture::new().await;
        accept_session(&fixture, case, |row| {
            row.attention_seq = Some(50);
            row.attention_at = Some(1);
            change(row);
        })
        .await;
    }
}

#[tokio::test]
async fn an_open_choice_and_a_ready_plan_are_accepted() {
    let fixture = Fixture::new().await;
    accept_session(&fixture, "choice", |row| {
        row.status = "awaiting_choice".to_owned();
        row.pending_choice = Some(vec![1; 16]);
        row.attention_kind = "awaiting_choice".to_owned();
        row.attention_choice = Some(vec![1; 16]);
        row.attention_seq = Some(50);
    })
    .await;
    let fixture = Fixture::new().await;
    accept_session(&fixture, "plan", |row| {
        row.attention_kind = "plan_ready".to_owned();
        row.attention_plan = Some(vec![1; 16]);
        row.attention_seq = Some(50);
    })
    .await;
}

#[tokio::test]
async fn session_catalog_checks_refuse_each_violation() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    let db = raw(&fixture).await;
    let base = SessionRow::base(project.project_id.as_bytes().to_vec());
    assert_violations!(db, base, [
        "created kind" => |row| row.created_kind = "robot".to_owned(),
        "created device length" => |row| {
            row.created_kind = "device".to_owned();
            row.created_device = Some(vec![1; 31]);
        },
        "device actor without id" => |row| row.created_kind = "device".to_owned(),
        "created_at" => |row| row.created_at = -1,
        "archived_at" => |row| {
            row.lifecycle = "archived".to_owned();
            row.archived_at = Some(-1);
            row.archived_kind = some_text("master");
        },
        "archived kind" => |row| {
            row.lifecycle = "archived".to_owned();
            row.archived_at = Some(1);
            row.archived_kind = some_text("robot");
        },
        "archived device length" => |row| {
            row.lifecycle = "archived".to_owned();
            row.archived_at = Some(1);
            row.archived_kind = some_text("device");
            row.archived_device = Some(vec![1; 31]);
        },
        "archived device without device kind" => |row| {
            row.lifecycle = "archived".to_owned();
            row.archived_at = Some(1);
            row.archived_kind = some_text("master");
            row.archived_device = Some(vec![1; 32]);
        },
        "archived without time" => |row| row.lifecycle = "archived".to_owned(),
        "time without archived" => |row| {
            row.archived_at = Some(1);
            row.archived_kind = some_text("master");
        },
        "archived time without actor" => |row| {
            row.lifecycle = "archived".to_owned();
            row.archived_at = Some(1);
        },
        "delete_requested_at" => |row| {
            row.lifecycle = "deleting".to_owned();
            row.delete_at = Some(-1);
            row.deleted_kind = some_text("master");
        },
        "deleted kind" => |row| {
            row.lifecycle = "deleting".to_owned();
            row.delete_at = Some(1);
            row.deleted_kind = some_text("robot");
        },
        "deleted device length" => |row| {
            row.lifecycle = "deleting".to_owned();
            row.delete_at = Some(1);
            row.deleted_kind = some_text("device");
            row.deleted_device = Some(vec![1; 31]);
        },
        "deleted device without device kind" => |row| {
            row.lifecycle = "deleting".to_owned();
            row.delete_at = Some(1);
            row.deleted_kind = some_text("master");
            row.deleted_device = Some(vec![1; 32]);
        },
        "deleting without time" => |row| row.lifecycle = "deleting".to_owned(),
        "time without deleting" => |row| {
            row.delete_at = Some(1);
            row.deleted_kind = some_text("master");
        },
        "delete time without actor" => |row| {
            row.lifecycle = "deleting".to_owned();
            row.delete_at = Some(1);
        },
    ]);
}

#[tokio::test]
async fn tombstone_checks_refuse_each_violation() {
    let fixture = Fixture::empty().await;
    let db = raw(&fixture).await;
    assert_violations!(db, TombstoneRow::base(), [
        "scope" => |row| row.scope = "project".to_owned(),
        "entity length" => |row| row.entity = vec![1; 15],
        "removed_at" => |row| row.removed_at = -1,
        "removed kind" => |row| row.removed_kind = "robot".to_owned(),
        "removed device length" => |row| {
            row.removed_kind = "device".to_owned();
            row.removed_device = Some(vec![1; 31]);
        },
        "device actor without id" => |row| row.removed_kind = "device".to_owned(),
        "master actor with id" => |row| row.removed_device = Some(vec![1; 32]),
    ]);
}

#[tokio::test]
async fn idempotency_checks_refuse_each_violation() {
    let fixture = Fixture::empty().await;
    let db = raw(&fixture).await;
    assert_violations!(db, IdempotencyRow::base(), [
        "actor key length" => |row| row.actor = vec![1; 31],
        "key length" => |row| row.key = vec![1; 15],
        "command kind length" => |row| row.kind = "x".repeat(49),
        "digest length" => |row| row.digest = vec![1; 31],
        "state" => |row| row.state = "unknown".to_owned(),
        "result length" => |row| row.result = Some(vec![1; 4097]),
        "done without result" => |row| row.result = None,
        "pending with result" => |row| {
            row.state = "pending".to_owned();
            row.pending_session = Some(vec![1; 16]);
        },
        "pending session length" => |row| {
            row.state = "pending".to_owned();
            row.result = None;
            row.pending_session = Some(vec![1; 15]);
        },
        "pending without session" => |row| {
            row.state = "pending".to_owned();
            row.result = None;
        },
        "done with a pending session" => |row| row.pending_session = Some(vec![1; 16]),
        "created_at" => |row| row.created_at = -1,
        "completed_at" => |row| row.completed_at = Some(-1),
    ]);
}

#[tokio::test]
async fn unique_columns_refuse_a_second_row() {
    let fixture = Fixture::empty().await;
    let db = raw(&fixture).await;
    let mut conn = db.pool().acquire().await.expect("connection");

    let first = ProjectRow::base();
    first.insert(&mut conn).await.expect("project");
    let mut same_seq = first.clone();
    same_seq.id = vec![2; 16];
    same_seq.name = "other".to_owned();
    same_seq.repo_path = "/other".to_owned();
    assert_code(
        same_seq.insert(&mut conn).await,
        SQLITE_CONSTRAINT_UNIQUE,
        "project change_seq",
    );
    let mut same_name = same_seq.clone();
    same_name.name.clone_from(&first.name);
    same_name.seq = 2;
    assert_code(
        same_name.insert(&mut conn).await,
        SQLITE_CONSTRAINT_UNIQUE,
        "project name",
    );

    let key = IdempotencyRow::base();
    key.insert(&mut conn).await.expect("record");
    assert_code(
        key.insert(&mut conn).await,
        SQLITE_CONSTRAINT_PRIMARYKEY,
        "idempotency key",
    );

    let credential = |n: u8, seq| {
        let mut row = ProfileRow::base();
        row.id = vec![n; 16];
        row.name = format!("profile {n}");
        row.credential = some_text("provider-same");
        row.secret_state = "set".to_owned();
        row.seq = seq;
        row
    };
    credential(1, 1).insert(&mut conn).await.expect("profile");
    assert_code(
        credential(2, 2).insert(&mut conn).await,
        SQLITE_CONSTRAINT_UNIQUE,
        "credential_ref",
    );

    let session = |n: u8, seq, attention_seq| {
        let mut row = SessionRow::base(vec![1; 16]);
        row.id = vec![n; 16];
        row.seq = seq;
        row.attention_seq = attention_seq;
        row.attention_kind = "turn_finished".to_owned();
        row
    };
    session(1, 200, Some(50))
        .insert(&mut conn)
        .await
        .expect("session");
    assert_code(
        session(2, 201, Some(50)).insert(&mut conn).await,
        SQLITE_CONSTRAINT_UNIQUE,
        "attention_seq",
    );
}

#[tokio::test]
async fn foreign_keys_are_enforced() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    let db = raw(&fixture).await;
    let mut conn = db.pool().acquire().await.expect("connection");

    let orphan = SessionRow::base(vec![9; 16]);
    assert_code(
        orphan.insert(&mut conn).await,
        SQLITE_CONSTRAINT_FOREIGNKEY,
        "session project",
    );
    let mut unknown_actor = SessionRow::base(project.project_id.as_bytes().to_vec());
    unknown_actor.created_kind = "device".to_owned();
    unknown_actor.created_device = Some(vec![9; 32]);
    assert_code(
        unknown_actor.insert(&mut conn).await,
        SQLITE_CONSTRAINT_FOREIGNKEY,
        "created_by device",
    );

    let id = project.project_id.as_bytes().as_slice();
    let in_use = SessionRow::base(id.to_vec());
    in_use.insert(&mut conn).await.expect("session");
    assert_code(
        sqlx::query!("DELETE FROM projects WHERE project_id = ?1", id)
            .execute(&mut *conn)
            .await
            .map(|_| ()),
        SQLITE_CONSTRAINT_TRIGGER,
        "project delete",
    );

    let other = fixture.store.begin_boot().await;
    assert!(other.is_ok(), "the second connection keeps working");
}

#[tokio::test]
async fn the_singleton_refuses_a_second_row() {
    let fixture = Fixture::empty().await;
    fixture
        .store
        .initialize_master(new_master())
        .await
        .expect("init");
    let db = raw(&fixture).await;
    let mut conn = db.pool().acquire().await.expect("connection");
    assert_code(
        MasterRow::base().insert(&mut conn).await,
        SQLITE_CONSTRAINT_PRIMARYKEY,
        "singleton",
    );
}
