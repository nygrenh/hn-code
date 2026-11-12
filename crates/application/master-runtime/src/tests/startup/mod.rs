//! Data directory checks, identity, reconcile and key-store reconcile at startup.
use crate::prelude::*;

use std::{fs, os::unix::fs::PermissionsExt};

use catalog::{SessionAvailability, SessionLifecycle};
use id_base::{MasterId, ProjectId, SessionId};
use key_store::{KeyAlias, KeyStore, WriteOnlySecret};
use session::{Session, SessionKey, SessionSeed, SessionStore};
use session_sqlite::SqliteSessionStore;
use tempfile::TempDir;
use tokio::time::timeout;
use work_queue::{Mode, QueueLimits};

use super::fixtures::{Env, WAIT, add_profile, create, register, shutdown, text_round};
use crate::{DataDir, ids::OsIds};

#[test]
fn data_dir_readable_by_others_is_insecure() {
    let root = TempDir::new().expect("temp dir");
    let data = root.path().join("data");
    fs::create_dir(&data).expect("data dir");
    fs::set_permissions(&data, fs::Permissions::from_mode(0o755)).expect("chmod");
    let error = DataDir::open(&data).expect_err("insecure dir refused");
    assert_eq!(error.kind(), ErrorKind::InsecurePermissions);
}

#[test]
fn relative_data_dir_is_invalid() {
    let error = DataDir::open("relative/data").expect_err("relative refused");
    assert_eq!(error.kind(), ErrorKind::Invalid { field: "data_dir" });
}

#[test]
fn second_master_on_the_same_data_dir_is_refused() {
    let root = TempDir::new().expect("temp dir");
    let data = root.path().join("data");
    let first = DataDir::open(&data).expect("first master");
    let error = DataDir::open(&data).expect_err("second master refused");
    assert_eq!(error.kind(), ErrorKind::DataDirLocked);
    drop(first);
    DataDir::open(&data).expect("lock released with the first master");
}

#[tokio::test(flavor = "multi_thread")]
async fn running_master_holds_the_data_dir_lock_until_shutdown() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let error = DataDir::open(&env.data).expect_err("locked while running");
    assert_eq!(error.kind(), ErrorKind::DataDirLocked);
    shutdown(runtime).await;
    DataDir::open(&env.data).expect("lock released after shutdown");
}

#[tokio::test(flavor = "multi_thread")]
async fn identity_mismatch_refuses_start() {
    let env = Env::new(Vec::new());
    shutdown(env.start().await).await;
    let other = crypto::generate_noise_keypair().expect("keypair");
    env.keys()
        .put_identity(&KeyAlias::master_identity(), &other)
        .expect("replace identity");
    let error = env
        .try_start(super::fixtures::config(|_| {}))
        .await
        .expect_err("mismatch refused");
    assert_eq!(error.kind(), ErrorKind::IdentityMismatch);
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_identity_refuses_start_of_an_existing_master() {
    let env = Env::new(Vec::new());
    shutdown(env.start().await).await;
    env.keys()
        .delete(&KeyAlias::master_identity())
        .expect("delete identity");
    let error = env
        .try_start(super::fixtures::config(|_| {}))
        .await
        .expect_err("missing identity refused");
    assert_eq!(error.kind(), ErrorKind::IdentityMismatch);
}

#[tokio::test(flavor = "multi_thread")]
async fn orphan_secret_is_removed_at_startup_and_referenced_one_kept() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let profile = add_profile(&runtime, "kept", Some("sk-kept")).await;
    shutdown(runtime).await;
    let orphan = KeyAlias::provider(&[9; 16]);
    env.keys()
        .put_provider_key(
            &orphan,
            WriteOnlySecret::new(b"sk-orphan".to_vec()).expect("secret"),
        )
        .expect("orphan written");
    shutdown(env.start().await).await;
    let missing = env
        .keys()
        .get_provider_key(&orphan)
        .expect_err("orphan removed");
    assert_eq!(missing.kind(), key_store::ErrorKind::NotFound);
    let kept = KeyAlias::provider(profile.parts().profile_id.as_bytes());
    assert_eq!(
        env.keys().get_provider_key(&kept).expect("kept").expose(),
        b"sk-kept"
    );
}

/// Writes a session database into `sessions/<id>` without a catalog row.
async fn orphan_dir(env: &Env, master_id: MasterId, project_id: ProjectId) -> SessionId {
    let session_id = SessionId::random().expect("entropy");
    let seed = SessionSeed {
        key: SessionKey {
            session_id,
            master_id,
        },
        project_id,
        mode: Mode::Ask,
        default_profile_id: None,
        policy: None,
        title: None,
        created_by: work_queue::Actor::Master,
        created_at: time_base::Timestamp::now().expect("clock"),
        limits: QueueLimits::default(),
        max_tool_rounds: 8,
    };
    let (genesis, _) = Session::create(&seed, &mut OsIds)
        .expect("genesis")
        .into_parts();
    let dir = env.session_dir(session_id);
    fs::create_dir_all(&dir).expect("session dir");
    let db = timeout(
        WAIT,
        SessionStore::create(
            &SqliteSessionStore::new(),
            &dir.join("session.db"),
            seed.meta(),
            genesis,
        ),
    )
    .await
    .expect("create in time")
    .expect("create database");
    drop(db);
    session_id
}

#[tokio::test(flavor = "multi_thread")]
async fn reconcile_adopts_an_orphan_directory_of_this_master() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let master_id = runtime.master_id();
    shutdown(runtime).await;
    let session_id = orphan_dir(&env, master_id, project.project_id).await;
    let runtime = env.start().await;
    let entry = runtime.get_session(session_id).await.expect("adopted");
    assert_eq!(entry.parts().lifecycle, SessionLifecycle::Active);
    assert_eq!(entry.parts().availability, SessionAvailability::Ok);
    assert_eq!(entry.parts().project_id, project.project_id);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reconcile_quarantines_a_directory_of_another_master() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    shutdown(runtime).await;
    let session_id = orphan_dir(&env, MasterId::from_bytes([9; 32]), project.project_id).await;
    let runtime = env.start().await;
    assert!(
        runtime.get_session(session_id).await.is_err(),
        "not adopted"
    );
    assert!(!env.session_dir(session_id).exists(), "moved away");
    let quarantined: Vec<String> = fs::read_dir(env.data.join("quarantine"))
        .expect("quarantine dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(quarantined.len(), 1);
    assert!(
        quarantined
            .first()
            .expect("one entry")
            .starts_with(&session_id.to_string())
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reconcile_marks_a_session_without_directory_missing() {
    let env = Env::new(vec![text_round("hi")]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let session = create(&runtime, &project, None).await;
    let session_id = session.parts().session_id;
    shutdown(runtime).await;
    fs::rename(env.session_dir(session_id), env.data.join("moved-away")).expect("move dir");
    let runtime = env.start().await;
    let entry = runtime.get_session(session_id).await.expect("row kept");
    assert!(matches!(
        entry.parts().availability,
        SessionAvailability::Missing(_)
    ));
    let error = runtime
        .enqueue(session_id, super::fixtures::turn_request("hello"))
        .await
        .expect_err("missing session refuses work");
    assert_eq!(error.kind(), ErrorKind::SessionUnavailable);
    shutdown(runtime).await;
}
