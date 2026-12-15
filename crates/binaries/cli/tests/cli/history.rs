//! Lifecycle, queue, history and policy subcommands against the fake master:
//! what reaches it, the JSON shapes, and the conflict exit code.

use crate::common::Env;
use crate::fake::{FakeMaster, Options, Seen};
use crate::queue_script::{BUSY, RETRIED, REVISION, RULE};
use crate::script::{EXEC_ITEM, EXEC_OUTPUT, ITEM, SESSION, TURN};

async fn paired() -> (Env, FakeMaster) {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

fn error_json(stderr: &str) -> serde_json::Value {
    serde_json::from_str(stderr.lines().last().unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_archive_unarchive_and_delete_reach_the_master() {
    let (env, fake) = paired().await;
    let session = SESSION.to_string();
    let renamed = env
        .run(&["--json", "sessions", "rename", &session, "better"], "")
        .await
        .json();
    assert_eq!(renamed["session"]["title"], "better");
    let archived = env
        .run(&["--json", "sessions", "archive", &session], "")
        .await
        .json();
    assert_eq!(archived["session"]["archived"], true);
    let unarchived = env.run(&["sessions", "unarchive", &session], "").await;
    assert_eq!(unarchived.code, 0, "{unarchived:?}");
    assert!(
        unarchived.stdout.starts_with("unarchived "),
        "{unarchived:?}"
    );
    let deleted = env
        .run(&["--json", "sessions", "delete", &session, "--yes"], "")
        .await
        .json();
    assert_eq!(deleted["deleted"], session);
    assert_eq!(
        fake.seen(),
        [
            Seen::Rename(String::from("better")),
            Seen::Archive,
            Seen::Unarchive,
            Seen::Delete
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_without_yes_and_an_empty_title_are_refused_before_sending() {
    let (env, fake) = paired().await;
    let session = SESSION.to_string();
    let delete = env.run(&["sessions", "delete", &session], "").await;
    assert_eq!(delete.code, 2, "{delete:?}");
    assert!(delete.stderr.contains("--yes"), "{delete:?}");
    let rename = env.run(&["sessions", "rename", &session, "  "], "").await;
    assert_eq!(rename.code, 2, "{rename:?}");
    assert!(fake.seen().is_empty(), "nothing reached the master");
}

#[tokio::test(flavor = "multi_thread")]
async fn archiving_a_busy_session_exits_with_the_conflict_code() {
    let (env, _fake) = paired().await;
    let run = env
        .run(&["--json", "sessions", "archive", &BUSY.to_string()], "")
        .await;
    assert_eq!(run.code, 12, "{run:?}");
    let error = error_json(&run.stderr);
    assert_eq!(error["error"]["kind"], "conflict");
    assert_eq!(error["error"]["exit_code"], 12);
}

#[tokio::test(flavor = "multi_thread")]
async fn search_returns_matching_titles_only() {
    let (env, fake) = paired().await;
    let found = env
        .run(&["--json", "sessions", "search", "fir"], "")
        .await
        .json();
    assert_eq!(found["sessions"][0]["id"], SESSION.to_string());
    let none = env
        .run(&["--json", "sessions", "search", "nothing"], "")
        .await
        .json();
    assert_eq!(none["sessions"].as_array().unwrap().len(), 0);
    assert_eq!(fake.seen()[0], Seen::Search(String::from("fir")));
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_lists_items_with_their_revision() {
    let (env, _fake) = paired().await;
    let listed = env
        .run(&["--json", "queue", &SESSION.to_string()], "")
        .await
        .json();
    assert_eq!(listed["items"][0]["id"], ITEM.to_string());
    assert_eq!(listed["items"][0]["revision"], REVISION);
    assert_eq!(listed["items"][0]["delivery"], "next_turn");
    assert_eq!(listed["complete"], true);
    let text = env.run(&["queue", "ls", &SESSION.to_string()], "").await;
    assert_eq!(text.code, 0, "{text:?}");
    assert!(text.stdout.contains(&format!("rev {REVISION}")), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_edits_read_the_current_revision_when_none_is_given() {
    let (env, fake) = paired().await;
    let session = SESSION.to_string();
    let item = ITEM.to_string();
    let moved = env
        .run(&["--json", "queue", "move", &session, &item, "--tail"], "")
        .await
        .json();
    assert_eq!(moved["item"]["revision"], REVISION + 1);
    let steered = env
        .run(&["--json", "queue", "steer", &session, &item], "")
        .await
        .json();
    assert_eq!(steered["item"]["delivery"], "steer");
    let edited = env
        .run(&["queue", "edit", &session, &item, "-"], "new text\n")
        .await;
    assert_eq!(edited.code, 0, "{edited:?}");
    let cancelled = env
        .run(&["--json", "queue", "cancel", &session, &item], "")
        .await
        .json();
    assert_eq!(cancelled["item"]["state"], "cancelled");
    assert_eq!(
        fake.seen(),
        [
            Seen::Move { expected: REVISION },
            Seen::Options {
                expected: REVISION,
                steer: true
            },
            Seen::Replace { expected: REVISION },
            Seen::Cancel { expected: None },
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stale_revision_exits_12_and_rebase_retries_at_the_current_one() {
    let (env, fake) = paired().await;
    let session = SESSION.to_string();
    let item = ITEM.to_string();
    let stale = env
        .run(
            &[
                "--json",
                "queue",
                "move",
                &session,
                &item,
                "--head",
                "--revision",
                "1",
            ],
            "",
        )
        .await;
    assert_eq!(stale.code, 12, "{stale:?}");
    let error = error_json(&stale.stderr);
    assert_eq!(error["error"]["kind"], "conflict");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--rebase"),
        "{stale:?}"
    );
    let rebased = env
        .run(
            &[
                "--json",
                "--rebase",
                "queue",
                "move",
                &session,
                &item,
                "--head",
                "--revision",
                "1",
            ],
            "",
        )
        .await
        .json();
    assert_eq!(rebased["item"]["revision"], REVISION + 1);
    let cancel = env
        .run(&["queue", "cancel", &session, &item, "--revision", "7"], "")
        .await;
    assert_eq!(
        cancel.code, 12,
        "a conditional cancel is revision-checked: {cancel:?}"
    );
    assert_eq!(
        fake.seen(),
        [
            Seen::Move { expected: 1 },
            Seen::Move { expected: 1 },
            Seen::Move { expected: REVISION },
            Seen::Cancel { expected: Some(7) },
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_queues_a_linked_item_and_a_non_retryable_one_exits_12() {
    let (env, fake) = paired().await;
    let session = SESSION.to_string();
    let retried = env
        .run(&["--json", "retry", &session, &RETRIED.to_string()], "")
        .await
        .json();
    assert_eq!(retried["item"]["id"], RETRIED.to_string());
    let refused = env.run(&["retry", &session, &ITEM.to_string()], "").await;
    assert_eq!(refused.code, 12, "{refused:?}");
    assert_eq!(fake.seen(), [Seen::Retry(RETRIED), Seen::Retry(ITEM)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn regenerate_defaults_to_the_last_turn_and_edit_resend_names_one() {
    let (env, fake) = paired().await;
    let session = SESSION.to_string();
    let regenerated = env
        .run(&["--json", "regenerate", &session], "")
        .await
        .json();
    assert_eq!(regenerated["item"]["kind"], "regenerate");
    let edited = env
        .run(
            &["edit-resend", &session, &TURN.to_string(), "try again"],
            "",
        )
        .await;
    assert_eq!(edited.code, 0, "{edited:?}");
    assert!(edited.stdout.starts_with("queued "), "{edited:?}");
    assert_eq!(
        fake.seen(),
        [Seen::Regenerate(TURN), Seen::EditResend(TURN)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn branch_list_marks_the_active_path_and_switch_picks_the_newest_leaf() {
    let (env, fake) = paired().await;
    let session = SESSION.to_string();
    let tree = env
        .run(&["--json", "branch", "list", &session], "")
        .await
        .json();
    assert_eq!(tree["turns"][0]["id"], TURN.to_string());
    assert_eq!(tree["turns"][0]["active"], true);
    assert_eq!(tree["turns"][0]["siblings"], 1);
    let switched = env
        .run(
            &["--json", "branch", "switch", &session, &TURN.to_string()],
            "",
        )
        .await
        .json();
    assert_eq!(switched["leaf"], TURN.to_string());
    assert_eq!(switched["item"]["kind"], "set_active_branch");
    let unknown = env
        .run(&["branch", "switch", &session, &RETRIED.to_string()], "")
        .await;
    assert_eq!(unknown.code, 2, "{unknown:?}");
    assert_eq!(fake.seen(), [Seen::SetBranch(TURN)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn policy_show_lists_rule_ids_and_set_sends_the_changes() {
    let (env, fake) = paired().await;
    let session = SESSION.to_string();
    let shown = env
        .run(&["--json", "policy", "show", &session], "")
        .await
        .json();
    assert_eq!(shown["mode"], "plan");
    assert_eq!(shown["allow_rules"][0]["id"], RULE.to_string());
    assert_eq!(
        shown["allow_rules"][0]["rule"],
        "run_command:run_process:argv=cargo"
    );
    let set = env
        .run(
            &[
                "--json",
                "policy",
                "set",
                &session,
                "--allow",
                "write_file:write_workspace",
                "--remove-rule",
                &RULE.to_string(),
                "--approval-timeout",
                "120",
            ],
            "",
        )
        .await
        .json();
    assert_eq!(set["item"]["kind"], "set_policy");
    let nothing = env.run(&["policy", "set", &session], "").await;
    assert_eq!(nothing.code, 2, "{nothing:?}");
    let malformed = env
        .run(&["policy", "set", &session, "--allow", "read_file"], "")
        .await;
    assert_eq!(malformed.code, 2, "{malformed:?}");
    assert!(
        malformed.stderr.contains("malformed --allow rule"),
        "{malformed:?}"
    );
    assert_eq!(fake.seen(), [Seen::SetPolicy { add: 1, remove: 1 }]);
}

#[tokio::test(flavor = "multi_thread")]
async fn title_generate_queues_a_background_item() {
    let (env, fake) = paired().await;
    let queued = env
        .run(&["--json", "title", "generate", &SESSION.to_string()], "")
        .await
        .json();
    assert_eq!(queued["item"]["kind"], "generate_title");
    assert_eq!(queued["item"]["lane"], "background");
    assert_eq!(fake.seen(), [Seen::Title]);
}

#[tokio::test(flavor = "multi_thread")]
async fn exec_wait_prints_the_finished_action_and_exits_with_its_outcome() {
    let (env, _fake) = paired().await;
    let session = SESSION.to_string();
    let waited = env
        .run(
            &["--json", "exec", &session, "--wait", "--", "cargo", "test"],
            "",
        )
        .await
        .json();
    assert_eq!(waited["item"]["id"], EXEC_ITEM.to_string());
    assert_eq!(waited["result"]["outcome"], "succeeded");
    assert_eq!(waited["result"]["exit_code"], 0);
    assert_eq!(waited["result"]["output_preview"], EXEC_OUTPUT);
    let text = env
        .run(&["exec", &session, "--wait", "--", "cargo", "test"], "")
        .await;
    assert_eq!(text.code, 0, "{text:?}");
    assert!(text.stdout.contains(EXEC_OUTPUT), "{text:?}");
    assert!(text.stdout.contains("succeeded · exit 0"), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn masters_rm_forgets_the_master_and_an_unknown_one_is_a_usage_error() {
    let (env, fake) = paired().await;
    let unknown = env.run(&["masters", "rm", "nope"], "").await;
    assert_eq!(unknown.code, 2, "{unknown:?}");
    let removed = env
        .run(&["--json", "masters", "rm", "fake"], "")
        .await
        .json();
    assert_eq!(removed["removed"], fake.id().to_string());
    let listed = env.run(&["--json", "masters", "ls"], "").await.json();
    assert_eq!(listed["masters"].as_array().unwrap().len(), 0, "{listed}");
    let again = env.run(&["sessions", "ls"], "").await;
    assert_eq!(again.code, 2, "no master is registered any more: {again:?}");
}
