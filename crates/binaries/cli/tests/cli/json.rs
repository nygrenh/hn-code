//! JSON output shape and exit code of each subcommand.

use event_records::TurnOutcome;

use crate::common::Env;
use crate::fake::{FakeMaster, Options};
use crate::script::{ITEM, PROJECT, REPLY, SERVED_MODEL, SESSION, STOP_ITEM};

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
    assert!(
        !line.contains(&fake.id().to_string()),
        "ids stay out of text: {line}"
    );
    for part in ["active", "ready ", "auto-connect on"] {
        assert!(line.contains(part), "{part} in {line}");
    }
    // A second pairing with the same master updates it.
    let again = env
        .run(
            &["--json", "masters", "add"],
            &format!("{}\n", fake.invite_uri()),
        )
        .await;
    assert_eq!(again.code, 0, "{again:?}");
    assert_eq!(again.json()["updated"], true);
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
    let repo = env.path().join("mine");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let path = repo.canonicalize().unwrap();
    let added = env
        .run(
            &["--json", "projects", "add", "mine", path.to_str().unwrap()],
            "",
        )
        .await
        .json();
    assert_eq!(added["project"]["name"], "mine");
    assert_eq!(added["project"]["repo_path"], path.to_str().unwrap());
    assert_eq!(added["replayed"], false);
    let listed = env.run(&["--json", "projects", "ls"], "").await.json();
    let project = &listed["projects"][0];
    assert_eq!(project["id"], PROJECT.to_string());
    for field in ["name", "repo_path", "archived", "created_at", "revision"] {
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
    assert_eq!(done["turn"]["reasoning_tokens"], 3);
    assert_eq!(done["turn"]["cost_usd"], "0.0042");
    assert_eq!(done["turn"]["served_model"], SERVED_MODEL);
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
async fn a_cut_reply_has_its_own_exit_code_and_facts() {
    let (env, _fake) = paired_with(Options {
        outcome: TurnOutcome::CutOff,
        ..Options::default()
    })
    .await;
    let session = SESSION.to_string();
    let send = ["send", "--wait", "--session", &session, "hello"];
    let text = env.run(&send, "").await;
    assert_eq!(text.code, 13, "{text:?}");
    assert!(text.stdout.contains("Second line."), "{text:?}");
    assert!(text.stdout.contains("reached its output limit"), "{text:?}");
    let json = env.run(&[&["--json"][..], &send].concat(), "").await;
    assert_eq!(json.code, 13, "{json:?}");
    let body: serde_json::Value = serde_json::from_str(&json.stdout).unwrap();
    let turn = &body["turn"];
    assert_eq!(turn["outcome"], "cut_off");
    assert_eq!(
        turn["cut"],
        serde_json::json!({
            "reason": "output_limit",
            "output_tokens": 8_192,
            "reasoning_tokens": 8_000,
            "limit": "profile",
            "limit_tokens": 8_192,
        })
    );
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
    let finished = &records[4];
    assert_eq!(
        finished,
        &serde_json::json!({
            "type": "turn_finished",
            "changes": null,
            "turn": records[4]["turn"],
            "outcome": "completed",
            "failure_class": null,
            "cut": null,
            "message": null,
            "provider_detail": null,
            "rounds": 1,
            "input_tokens": 10,
            "output_tokens": 5,
            "reasoning_tokens": 3,
            "cache_read_tokens": 2,
            "cache_write_tokens": 0,
            "cost_usd": "0.0042",
            "session_cost_usd": "0.0042",
            "upstream_cost_usd": null,
            "served_model": SERVED_MODEL,
        })
    );
    let plain = env
        .run(&["follow", "--replay-only", "--session", &session], "")
        .await;
    assert_eq!(plain.code, 0, "{plain:?}");
    for line in [
        "› hello",
        "Hello from the fake.",
        "Second line.",
        "─ completed",
        "in 10, out 5, reason 3, cache 2, $0.0042, via openai/gpt-5-mini",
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
    env.set("HN_CODE_TIMEOUT", "2");
    let run = env.run(&["--json", "projects", "ls"], "").await;
    assert_eq!(run.code, 4, "{run:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_registry_prints_a_hint_in_text_and_stays_empty_in_json() {
    let env = Env::new();
    let text = env.run(&["masters", "ls"], "").await;
    assert_eq!(text.code, 0, "{text:?}");
    assert_eq!(text.stdout, "", "stdout stays machine-clean");
    assert!(text.stderr.contains("No masters yet"), "{text:?}");
    assert!(text.stderr.contains("hn-code setup"), "{text:?}");
    let json = env.run(&["--json", "masters", "ls"], "").await;
    assert_eq!(json.json()["masters"], serde_json::json!([]));
    assert_eq!(json.stderr, "");
}
