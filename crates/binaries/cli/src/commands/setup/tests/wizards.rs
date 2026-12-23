//! Whole wizards over the real event loop with a fake master.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use tui_wizard::Outcome;

use super::{
    FakeOps, facts, local_master, profile_row, project_row, repo, rig, script, session_row,
};
use crate::commands::setup::flow::Kind;

/// Keys of a first run on a bare machine up to the review's confirmation.
fn first_run_keys(path: &str) -> Vec<&str> {
    vec![
        "<enter>", // run hn-code on this computer
        "-2", "<enter>", // device name
        "<enter>", // OpenRouter
        "<enter>", // first catalogue row
        "<enter>", // thinking
        "<enter>", // model name
        "sk-test", "<enter>", // key
        "<enter>", // backup models
        "<enter>", // privacy
        path, "<enter>", // project folder
        "<enter>", // project name
        "<enter>", // mode
        "<enter>", // title
        "<enter>", // review: set up
    ]
}

#[tokio::test]
async fn first_run_starts_the_server_and_creates_everything() {
    let dir = repo();
    let path = dir.path().to_str().unwrap().to_owned();
    let (ops, log) = FakeOps::new(facts());
    let mut rig = rig(Kind::FirstRun, Vec::new(), ops, log);
    let mut keys = first_run_keys(&path);
    keys.push("<enter>");
    let (result, screen) = rig.run(script(&keys)).await;
    assert_eq!(result.unwrap(), Outcome::Completed);
    let log = rig.log();
    let expected = [
        "start_local invite=true".to_owned(),
        "pair host".to_owned(),
        "open".to_owned(),
        "catalogue".to_owned(),
        "probe".to_owned(),
        "rename host-2".to_owned(),
        "add_profile one a/one key=sk-test context=Some((128000, Catalogue))".to_owned(),
    ];
    assert_eq!(log[..7], expected);
    assert!(log[7].starts_with("register_project "), "{log:?}");
    assert!(log[7].ends_with(&path), "{log:?}");
    assert!(
        log[8].starts_with("create_session None agent profile=true"),
        "{log:?}"
    );
    assert_eq!(log.len(), 9);
    let last = screen.frames.last().unwrap();
    assert!(
        last.contains("hn-code is ready") && last.contains("`hn-code`"),
        "{last}"
    );
    assert!(!last.contains("sk-test"));
}

#[tokio::test]
async fn a_failed_session_retries_without_creating_the_project_again() {
    let dir = repo();
    let path = dir.path().to_str().unwrap().to_owned();
    let (mut ops, log) = FakeOps::new(facts());
    ops.fail_session = 1;
    let mut rig = rig(Kind::FirstRun, Vec::new(), ops, log);
    // After the review the session fails once; Enter on the failed screen retries.
    let mut keys = first_run_keys(&path);
    keys.extend(["<enter>", "<enter>"]);
    let (result, screen) = rig.run(script(&keys)).await;
    assert_eq!(result.unwrap(), Outcome::Completed);
    let log = rig.log();
    let count = |prefix: &str| log.iter().filter(|line| line.starts_with(prefix)).count();
    assert_eq!(count("add_profile"), 1, "{log:?}");
    assert_eq!(count("register_project"), 1, "{log:?}");
    assert_eq!(count("create_session"), 2, "{log:?}");
    assert!(
        screen
            .frames
            .iter()
            .any(|frame| frame.contains("could not be reached"))
    );
}

#[tokio::test]
async fn a_project_the_master_rejects_returns_to_its_path_with_the_profile_kept() {
    let dir = repo();
    let path = dir.path().to_str().unwrap().to_owned();
    let (mut ops, log) = FakeOps::new(facts());
    ops.fail_project = 1;
    let mut rig = rig(Kind::FirstRun, Vec::new(), ops, log);
    // After the rejection: keep the path, accept the name, mode, title, review, done.
    let mut keys = first_run_keys(&path);
    keys.extend(["<enter>"; 6]);
    let (result, screen) = rig.run(script(&keys)).await;
    assert_eq!(result.unwrap(), Outcome::Completed);
    let log = rig.log();
    let count = |prefix: &str| log.iter().filter(|line| line.starts_with(prefix)).count();
    assert_eq!(count("add_profile"), 1, "{log:?}");
    assert_eq!(count("register_project"), 2, "{log:?}");
    assert_eq!(count("create_session"), 1, "{log:?}");
    assert!(
        screen
            .frames
            .iter()
            .any(|frame| frame.contains("already registered"))
    );
}

#[tokio::test]
async fn an_empty_key_is_refused_inline_and_nothing_is_created() {
    let (ops, log) = FakeOps::new(facts());
    let mut rig = rig(Kind::FirstRun, Vec::new(), ops, log);
    // master, device, provider, model, reasoning, name, then an empty key.
    let keys = vec![
        "<enter>", "<enter>", "<enter>", "<enter>", "<enter>", "<enter>", "<enter>",
    ];
    let (result, screen) = rig.run(script(&keys)).await;
    result.unwrap_err();
    assert_eq!(rig.wizard.current_id().map(AsRef::as_ref), Some("key"));
    assert!(
        screen
            .frames
            .iter()
            .any(|frame| frame.contains("needs a key"))
    );
    assert!(
        rig.log()
            .iter()
            .all(|line| !line.starts_with("add_profile"))
    );
}

#[tokio::test]
async fn local_discovery_retries_authentication_without_losing_other_answers() {
    let (mut ops, log) = FakeOps::new(facts());
    ops.auth_failures = 1;
    let mut rig = rig(Kind::Profile, vec![local_master(false)], ops, log);
    let mut keys = vec![
        "<down>",
        "<down>",
        "<enter>", // local model server
        "<enter>", // preset address
        "wrong-key",
        "<enter>", // key rejected without clearing earlier answers
    ];
    keys.extend(["<backspace>"; 9]);
    keys.extend([
        "right-key",
        "<enter>", // retry and discover models
        "<enter>", // one discovered model
        "<enter>", // reasoning
        "<enter>", // keep reported context opt-in off
        "<enter>", // suggested profile name
        "<enter>",
        "<enter>",
        "<enter>", // review, save, done
    ]);
    let (result, screen) = rig.run(script(&keys)).await;
    assert_eq!(result.unwrap(), Outcome::Completed);
    let log = rig.log();
    assert!(
        log.iter().any(|line| {
            line == "add_profile test-model local/test-model key=right-key context=None"
        }),
        "{log:?}\n{:#?}",
        screen.frames
    );
    assert!(
        log.iter()
            .any(|line| line.starts_with("probe_local http://127.0.0.1:30000/v1 key=true")),
        "{log:?}"
    );
    assert!(
        screen
            .frames
            .iter()
            .any(|frame| frame.contains("needs an API key"))
    );
}

#[tokio::test]
async fn local_picker_refuses_a_custom_model_id_outside_the_discovered_list() {
    let (ops, log) = FakeOps::new(facts());
    let mut rig = rig(Kind::Profile, vec![local_master(false)], ops, log);
    let keys = [
        "<down>",
        "<down>",
        "<enter>", // local model server
        "<enter>", // preset address
        "local-key",
        "<enter>", // discover the listed models
        "not-listed",
        "<enter>",
    ];
    let (result, screen) = rig.run(script(&keys)).await;
    result.unwrap_err();
    assert_eq!(rig.wizard.current_id().map(AsRef::as_ref), Some("model"));
    assert!(
        screen
            .frames
            .iter()
            .any(|frame| frame.contains("returned by the local server"))
    );
    assert!(
        rig.log()
            .iter()
            .all(|line| !line.starts_with("add_profile"))
    );
}

#[tokio::test]
async fn a_relative_or_missing_path_is_refused_before_anything_is_sent() {
    let (ops, log) = FakeOps::new(facts());
    let mut rig = rig(Kind::FirstRun, Vec::new(), ops, log);
    let mut keys = vec![
        "<enter>", "<enter>", "<enter>", "<enter>", "<enter>", "<enter>", "sk-1", "<enter>",
        "<enter>", "<enter>",
    ];
    keys.extend(["/definitely/not/here", "<enter>"]);
    let (result, screen) = rig.run(script(&keys)).await;
    result.unwrap_err();
    assert_eq!(
        rig.wizard.current_id().map(AsRef::as_ref),
        Some("project_path")
    );
    assert!(
        screen
            .frames
            .iter()
            .any(|frame| frame.contains("does not exist"))
    );
    assert!(
        rig.log()
            .iter()
            .all(|line| !line.starts_with("register_project"))
    );
}

#[tokio::test]
async fn cancelling_says_what_was_already_done() {
    let (ops, log) = FakeOps::new(facts());
    let mut rig = rig(Kind::FirstRun, Vec::new(), ops, log);
    let (result, screen) = rig.run(script(&["<esc>", "y"])).await;
    assert_eq!(result.unwrap(), Outcome::Cancelled);
    assert_eq!(rig.host.note(), "Nothing has been changed yet.");
    assert!(
        screen
            .frames
            .iter()
            .any(|frame| frame.contains("Nothing has been changed yet."))
    );
}

#[tokio::test]
async fn a_known_local_server_that_is_down_is_started_on_yes() {
    let mut set = facts();
    set.profiles.push(profile_row());
    set.projects.push(project_row("/code/app"));
    set.sessions.push(session_row());
    let (ops, log) = FakeOps::new(set);
    let mut rig = rig(Kind::FirstRun, vec![local_master(true)], ops, log);
    // master, start it, (connect), device, done: nothing is left to review.
    let (result, screen) = rig
        .run(script(&["<enter>", "<enter>", "<enter>", "<enter>"]))
        .await;
    assert_eq!(result.unwrap(), Outcome::Completed);
    assert_eq!(rig.log(), ["start_local invite=false", "open"]);
    let last = screen.frames.last().unwrap();
    assert!(
        last.contains("hn-code is ready") && last.contains("the hn-code server was started"),
        "{last}"
    );
}

#[tokio::test]
async fn declining_to_start_the_server_is_refused_with_a_reason() {
    let (ops, log) = FakeOps::new(facts());
    let mut rig = rig(Kind::FirstRun, vec![local_master(true)], ops, log);
    let (result, screen) = rig.run(script(&["<enter>", "n", "<enter>"])).await;
    result.unwrap_err();
    assert!(
        screen
            .frames
            .iter()
            .any(|frame| frame.contains("needs its server"))
    );
    assert!(rig.log().is_empty());
}

#[tokio::test]
async fn the_invite_wizard_creates_one_link_and_keeps_it_for_printing() {
    let (ops, log) = FakeOps::new(facts());
    let mut rig = rig(Kind::Invite, vec![local_master(false)], ops, log);
    let keys = ["new laptop", "<enter>", "<enter>", "<enter>", "<enter>"];
    let (result, screen) = rig.run(script(&keys)).await;
    assert_eq!(result.unwrap(), Outcome::Completed);
    assert!(
        rig.log()
            .contains(&"create_invite new devicenew laptop 600".to_owned()),
        "{:?}",
        rig.log()
    );
    assert_eq!(rig.host.invite_link(), Some("hn-code://pair?link"));
    let last = screen.frames.last().unwrap();
    assert!(
        !last.contains("hn-code://pair"),
        "the link is printed after the screen closes"
    );
}

#[tokio::test]
async fn the_policy_wizard_changes_only_what_was_chosen() {
    let mut set = facts();
    set.profiles.push(profile_row());
    set.projects.push(project_row("/code/app"));
    set.sessions.push(session_row());
    let (ops, log) = FakeOps::new(set);
    let mut rig = rig(Kind::Policy, vec![local_master(false)], ops, log);
    // mode keep, model keep, timeout: down twice is 5 minutes, review, done.
    let keys = [
        "<enter>", "<enter>", "<down>", "<down>", "<enter>", "<enter>", "<enter>",
    ];
    let (result, _screen) = rig.run(script(&keys)).await;
    assert_eq!(result.unwrap(), Outcome::Completed);
    assert!(
        rig.log()
            .contains(&"set_policy mode=None profile=false timeout=Seconds(300)".to_owned()),
        "{:?}",
        rig.log()
    );
}

#[tokio::test]
async fn the_policy_wizard_without_sessions_fails_the_connection_check_with_advice() {
    let (ops, log) = FakeOps::new(facts());
    let mut rig = rig(Kind::Policy, vec![local_master(false)], ops, log);
    let (result, screen) = rig.run(script(&["<enter>"])).await;
    result.unwrap_err();
    assert!(
        screen
            .frames
            .iter()
            .any(|frame| frame.contains("no sessions yet"))
    );
}
