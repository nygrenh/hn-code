//! JSON output shape and exit code of each subcommand.

use event_records::TurnOutcome;

use crate::common::Env;
use crate::fake::{FakeMaster, Options};
use crate::script::{ITEM, PROFILE, PROJECT, REPLY, SESSION, STOP_ITEM};

async fn paired() -> (Env, FakeMaster) {
    paired_with(Options::default()).await
}

async fn paired_with(options: Options) -> (Env, FakeMaster) {
    let fake = FakeMaster::start(options).await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

#[tokio::test(flavor = "multi_thread")]
async fn masters_add_and_ls_print_the_paired_master() {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    let added = env.pair(&fake).await.json();
    assert_eq!(added["master"]["id"], fake.id().to_string());
    assert_eq!(added["master"]["label"], "fake");
    assert_eq!(added["master"]["auto_connect"], true);
    assert_eq!(added["master"]["endpoints"].as_array().unwrap().len(), 1);
    assert_eq!(added["device"]["id"].as_str().unwrap().len(), 64);
    assert_eq!(added["master"]["state"], "active");
    let listed = env.run(&["--json", "masters", "ls"], "").await.json();
    assert_eq!(listed["masters"].as_array().unwrap().len(), 1);
    let master = &listed["masters"][0];
    for field in [
        "id",
        "label",
        "endpoints",
        "auto_connect",
        "state",
        "added_at",
    ] {
        assert_eq!(master[field], added["master"][field], "{field}");
    }
    assert!(
        master["last_ready_at"].is_string(),
        "pairing reached Ready: {master}"
    );
    let text = env.run(&["masters", "ls"], "").await;
    assert_eq!(text.code, 0, "{text:?}");
    let line = text.stdout.trim();
    assert!(line.starts_with("fake  "), "{line}");
    for part in [
        fake.id().to_string().as_str(),
        "active",
        "ready ",
        "auto-connect on",
    ] {
        assert!(line.contains(part), "{part} in {line}");
    }
    // A second pairing with the same master is a usage error.
    let again = env
        .run(
            &["--json", "masters", "add"],
            &format!("{}\n", fake.invite_uri()),
        )
        .await;
    assert_eq!(again.code, 2, "{again:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn masters_add_with_a_wrong_code_exits_with_the_pairing_code() {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    let wrong = fake.invite_uri().replace("code=c0c0", "code=0bad");
    let run = env
        .run(&["--json", "masters", "add"], &format!("{wrong}\n"))
        .await;
    assert_eq!(run.code, 6, "{run:?}");
    let error: serde_json::Value =
        serde_json::from_str(run.stderr.lines().last().unwrap()).unwrap();
    assert_eq!(error["error"]["kind"], "pairing");
    assert_eq!(error["error"]["exit_code"], 6);
    let listed = env.run(&["--json", "masters", "ls"], "").await.json();
    assert!(
        listed["masters"].as_array().unwrap().is_empty(),
        "nothing registered"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn projects_add_and_ls_print_projects() {
    let (env, _fake) = paired().await;
    let added = env
        .run(&["--json", "projects", "add", "mine", "/srv/mine"], "")
        .await
        .json();
    assert_eq!(added["project"]["name"], "mine");
    assert_eq!(added["project"]["repo_path"], "/srv/mine");
    assert_eq!(added["replayed"], false);
    let listed = env.run(&["--json", "projects", "ls"], "").await.json();
    let project = &listed["projects"][0];
    assert_eq!(project["id"], PROJECT.to_string());
    for field in [
        "name",
        "repo_path",
        "default_branch",
        "archived",
        "created_at",
        "revision",
    ] {
        assert!(!project[field].is_null(), "{field} in {project}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sessions_new_and_ls_print_session_rows() {
    let (env, _fake) = paired().await;
    // The only project is chosen when none is given.
    let created = env
        .run(&["--json", "sessions", "new", "--mode", "agent"], "")
        .await
        .json();
    assert_eq!(created["session"]["id"], SESSION.to_string());
    assert_eq!(created["session"]["project"], PROJECT.to_string());
    let listed = env
        .run(&["--json", "sessions", "ls", "--limit", "10"], "")
        .await
        .json();
    assert_eq!(listed["more"], false);
    let row = &listed["sessions"][0];
    assert_eq!(row["status"], "idle");
    assert_eq!(row["title"], "first");
    assert_eq!(row["head_seq"], 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn profiles_add_and_ls_print_profiles_without_secrets() {
    let (env, fake) = paired().await;
    let added = env
        .run(
            &[
                "--json",
                "profiles",
                "add",
                "default",
                "--provider",
                "openai",
                "--model",
                "gpt",
            ],
            "sk-test-key\n",
        )
        .await
        .json();
    assert_eq!(added["profile"]["id"], PROFILE.to_string());
    assert_eq!(added["profile"]["has_secret"], true);
    assert_eq!(fake.secrets(), [b"sk-test-key".to_vec()]);
    let listed = env.run(&["--json", "profiles", "ls"], "").await.json();
    assert_eq!(listed["profiles"][0]["provider_kind"], "openai");
    assert!(listed["title_profile"].is_null());
    let none = env
        .run(
            &[
                "--json",
                "profiles",
                "add",
                "local",
                "--provider",
                "ollama",
                "--model",
                "m",
                "--no-secret",
            ],
            "",
        )
        .await
        .json();
    assert_eq!(none["profile"]["has_secret"], false);
    assert_eq!(fake.secrets().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn send_prints_the_queued_item_and_stop_the_accepted_stop() {
    let (env, _fake) = paired().await;
    let session = SESSION.to_string();
    let sent = env
        .run(&["--json", "send", "--session", &session, "hello"], "")
        .await
        .json();
    assert_eq!(sent["item"]["id"], ITEM.to_string());
    assert_eq!(sent["item"]["state"], "queued");
    assert_eq!(sent["item"]["kind"], "turn");
    let piped = env
        .run(&["--json", "send", "--session", &session], "from stdin\n")
        .await
        .json();
    assert_eq!(piped["item"]["id"], ITEM.to_string());
    let empty = env.run(&["send", "--session", &session], "  \n").await;
    assert_eq!(empty.code, 2, "{empty:?}");
    let stopped = env
        .run(&["--json", "stop", "--session", &session], "")
        .await
        .json();
    assert_eq!(stopped["stop_item"], STOP_ITEM.to_string());
    assert_eq!(stopped["targets"][0]["state"], "stopping");
}

#[tokio::test(flavor = "multi_thread")]
async fn send_wait_exits_with_the_turn_outcome() {
    let (env, _fake) = paired().await;
    let session = SESSION.to_string();
    let done = env
        .run(
            &["--json", "send", "--wait", "--session", &session, "hello"],
            "",
        )
        .await
        .json();
    assert_eq!(done["turn"]["outcome"], "completed");
    assert_eq!(done["turn"]["text"], REPLY);
    let plain = env
        .run(&["send", "--wait", "--session", &session, "hello"], "")
        .await;
    assert_eq!(plain.code, 0, "{plain:?}");
    assert_eq!(plain.stdout.matches("Second line.").count(), 1, "{plain:?}");

    let (failed_env, _failed) = paired_with(Options {
        outcome: TurnOutcome::Failed,
        ..Options::default()
    })
    .await;
    let failed = failed_env
        .run(&["send", "--wait", "--session", &session, "hello"], "")
        .await;
    assert_eq!(failed.code, 8, "{failed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn follow_replay_prints_each_unit_once() {
    let (env, _fake) = paired().await;
    let session = SESSION.to_string();
    let records = env
        .run(
            &["--json", "follow", "--replay-only", "--session", &session],
            "",
        )
        .await
        .ndjson();
    let types: Vec<&str> = records
        .iter()
        .map(|record| record["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        types,
        [
            "workspace_action",
            "turn_started",
            "user_message",
            "block",
            "turn_finished"
        ]
    );
    assert_eq!(records[3]["text"], REPLY);
    let plain = env
        .run(&["follow", "--replay-only", "--session", &session], "")
        .await;
    assert_eq!(plain.code, 0, "{plain:?}");
    for line in [
        "› hello",
        "Hello from the fake.",
        "Second line.",
        "─ completed",
    ] {
        assert_eq!(
            plain
                .stdout
                .lines()
                .filter(|row| row.contains(line))
                .count(),
            1,
            "{line}: {plain:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn local_failures_have_distinct_exit_codes() {
    let env = Env::new();
    let none = env.run(&["--json", "sessions", "ls"], "").await;
    assert_eq!(none.code, 2, "no master registered: {none:?}");
    let db = env.config_dir().join("client.db");
    set_application_id(&db, 0xdead_beef);
    let foreign = env.run(&["sessions", "ls"], "").await;
    assert_eq!(foreign.code, 3, "{foreign:?}");
    assert!(foreign.stderr.contains("client.db"), "{foreign:?}");
    let listed = env.run(&["masters", "ls"], "").await;
    assert_eq!(listed.code, 3, "{listed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_client_db_is_rebuilt_without_masters() {
    let env = Env::new();
    std::fs::create_dir_all(env.config_dir()).unwrap();
    let db = env.config_dir().join("client.db");
    std::fs::write(&db, "this is not a client database").unwrap();
    let rebuilt = env.run(&["sessions", "ls"], "").await;
    assert_eq!(rebuilt.code, 2, "no master registered: {rebuilt:?}");
    let listed = env.run(&["--json", "masters", "ls"], "").await;
    assert_eq!(listed.code, 0, "{listed:?}");
    assert!(listed.json()["masters"].as_array().unwrap().is_empty());
    let header = std::fs::read(&db).unwrap();
    assert!(
        header.starts_with(b"SQLite format 3\0"),
        "a usable database"
    );
}

/// Overwrites the `application_id` in the header of a closed database.
fn set_application_id(db: &std::path::Path, id: u32) {
    use std::io::{Seek, SeekFrom, Write};
    let mut name = db.as_os_str().to_owned();
    name.push("-wal");
    assert!(
        !std::path::Path::new(&name).exists(),
        "the wal was checkpointed"
    );
    let mut file = std::fs::OpenOptions::new().write(true).open(db).unwrap();
    file.seek(SeekFrom::Start(68)).unwrap();
    file.write_all(&id.to_be_bytes()).unwrap();
    file.sync_all().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_master_exits_with_the_unreachable_code() {
    let (mut env, fake) = paired().await;
    drop(fake);
    env.set("TAU_TIMEOUT", "2");
    let run = env.run(&["--json", "projects", "ls"], "").await;
    assert_eq!(run.code, 4, "{run:?}");
}
