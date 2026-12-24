//! SQL backstops of `0001`: one violating insert per CHECK, and the log triggers.
//!
//! Inserts run with deferred foreign keys and roll back, so a parent row is never needed
//! and every failure comes from the one changed column.
use sqlx::SqliteConnection;
use storage_base::SqliteDb;

use crate::support::empty_database;

pub const CONSTRAINT_CHECK: &str = "275";
pub const CONSTRAINT_FOREIGN_KEY: &str = "787";
pub const CONSTRAINT_TRIGGER: &str = "1811";
pub const CONSTRAINT_UNIQUE: &str = "2067";

pub async fn begin_deferred(db: &SqliteDb) -> sqlx::Transaction<'static, sqlx::Sqlite> {
    let mut tx = db.pool().begin().await.expect("begin");
    sqlx::query!("PRAGMA defer_foreign_keys = ON")
        .execute(&mut *tx)
        .await
        .expect("defer");
    tx
}

pub fn assert_code(result: Result<(), sqlx::Error>, code: &str, case: &str) {
    match result {
        Ok(()) => panic!("{case}: the statement must be refused"),
        Err(sqlx::Error::Database(database)) => assert_eq!(
            database.code().as_deref(),
            Some(code),
            "{case}: {}",
            database.message()
        ),
        Err(other) => panic!("{case}: unexpected error {other:?}"),
    }
}

table_row!(MetaRow,
    "INSERT INTO session_meta (singleton, session_id, master_id, project_id, event_format, created_at,
       created_by_kind, created_by_device) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    { singleton: i64, session_id: Vec<u8>, master_id: Vec<u8>, project_id: Vec<u8>, event_format: i64,
      created_at: i64, kind: String, device: Option<Vec<u8>> });

table_row!(LeaseRow,
    "INSERT INTO actor_lease (singleton, fence, holder, acquired_at, last_commit_at, clean_close)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    { singleton: i64, fence: i64, holder: Option<Vec<u8>>, acquired_at: Option<i64>,
      last_commit_at: Option<i64>, clean_close: i64 });

table_row!(EventRow,
    "INSERT INTO events (seq, event_id, kind, flags, occurred_at, actor_kind, actor_device, turn_id, record, hash)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    { seq: i64, event_id: Vec<u8>, kind: i64, flags: i64, occurred_at: i64, actor_kind: String,
      actor_device: Option<Vec<u8>>, turn_id: Option<Vec<u8>>, record: Vec<u8>, hash: Vec<u8> });

fn event_row(seq: i64) -> EventRow {
    let byte = u8::try_from(seq).unwrap();
    EventRow {
        seq,
        event_id: vec![byte; 16],
        kind: 1,
        flags: 1,
        occurred_at: 0,
        actor_kind: "master".to_owned(),
        actor_device: None,
        turn_id: None,
        record: vec![1],
        hash: vec![byte; 32],
    }
}

#[tokio::test]
async fn session_meta_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, MetaRow {
        singleton: 1,
        session_id: vec![1; 16],
        master_id: vec![2; 32],
        project_id: vec![3; 16],
        event_format: 1,
        created_at: 0,
        kind: "device".to_owned(),
        device: Some(vec![4; 32]),
    }, [
        "second singleton" => |row| row.singleton = 2,
        "session id length" => |row| row.session_id = vec![1; 15],
        "master id length" => |row| row.master_id = vec![1; 16],
        "project id length" => |row| row.project_id = vec![1; 32],
        "event format" => |row| row.event_format = 2,
        "negative time" => |row| row.created_at = -1,
        "actor kind" => |row| row.kind = "robot".to_owned(),
        "device length" => |row| row.device = Some(vec![1; 16]),
        "device without its id" => |row| row.device = None,
        "master with a device id" => |row| row.kind = "master".to_owned(),
    ]);
}

#[tokio::test]
async fn actor_lease_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, LeaseRow {
        singleton: 1,
        fence: 0,
        holder: None,
        acquired_at: None,
        last_commit_at: None,
        clean_close: 1,
    }, [
        "second singleton" => |row| row.singleton = 2,
        "negative fence" => |row| row.fence = -1,
        "holder length" => |row| row.holder = Some(vec![1; 15]),
        "acquired_at" => |row| row.acquired_at = Some(-1),
        "last_commit_at" => |row| row.last_commit_at = Some(-1),
        "clean_close" => |row| row.clean_close = 2,
    ]);
}

#[tokio::test]
async fn events_checks_refuse_bad_rows() {
    let (db, _dir) = empty_database().await;
    assert_violations!(&db, event_row(1), [
        "event id length" => |row| row.event_id = vec![1; 15],
        "kind zero" => |row| row.kind = 0,
        "kind too large" => |row| row.kind = 65_536,
        "flags too large" => |row| row.flags = 65_536,
        "negative time" => |row| row.occurred_at = -1,
        "actor kind" => |row| row.actor_kind = "robot".to_owned(),
        "actor device length" => |row| { row.actor_kind = "device".to_owned(); row.actor_device = Some(vec![1; 16]); },
        "device without its id" => |row| row.actor_kind = "device".to_owned(),
        "turn id length" => |row| row.turn_id = Some(vec![1; 15]),
        "empty record" => |row| row.record = Vec::new(),
        "oversized record" => |row| row.record = vec![0; 32_769],
        "hash length" => |row| row.hash = vec![1; 16],
    ]);
}

#[tokio::test]
async fn update_and_delete_on_events_abort() {
    let (db, _dir) = empty_database().await;
    let mut conn = db.pool().acquire().await.expect("connection");
    event_row(1).insert(&mut conn).await.expect("insert");
    let update = sqlx::query!("UPDATE events SET occurred_at = 5 WHERE seq = 1")
        .execute(&mut *conn)
        .await
        .map(drop);
    assert_code(update, CONSTRAINT_TRIGGER, "update");
    let delete = sqlx::query!("DELETE FROM events WHERE seq = 1")
        .execute(&mut *conn)
        .await
        .map(drop);
    assert_code(delete, CONSTRAINT_TRIGGER, "delete");
    let left = sqlx::query_scalar!("SELECT occurred_at FROM events")
        .fetch_one(&mut *conn)
        .await
        .expect("read");
    assert_eq!(left, 0);
}

#[tokio::test]
async fn an_event_insert_with_a_sequence_gap_aborts() {
    let (db, _dir) = empty_database().await;
    let mut conn = db.pool().acquire().await.expect("connection");
    assert_code(
        event_row(2).insert(&mut conn).await,
        CONSTRAINT_TRIGGER,
        "first event at 2",
    );
    event_row(1).insert(&mut conn).await.expect("insert");
    assert_code(
        event_row(3).insert(&mut conn).await,
        CONSTRAINT_TRIGGER,
        "gap after 1",
    );
    event_row(2).insert(&mut conn).await.expect("insert");
}
