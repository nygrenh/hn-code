//! Regressions from the acceptance walkthrough.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::path::PathBuf;

use tui_wizard::{Adjust, Answers, Outcome};

use super::{
    FakeOps, facts, local_master, model, plain, profile_row, project_row, repo, rig, script,
    session_row,
};
use crate::commands::setup::driver::drive;
use crate::commands::setup::facts::SessionLite;
use crate::commands::setup::flow::{Context, Kind, adjusts, model as flow_model};
use crate::commands::setup::overview::{self, Idle};

/// Keys of a first run up to and including the review's confirmation.
fn first_run_keys(path: &str) -> Vec<&str> {
    vec![
        "<enter>", "-2", "<enter>", "<enter>", "<enter>", "<enter>", "<enter>", "sk-test",
        "<enter>", "<enter>", "<enter>", path, "<enter>", "<enter>", "<enter>", "<enter>",
        "<enter>",
    ]
}

/// The `N` and `M` of a header such as `Set up hn-code · Step 3 of 9`.
fn step_of(frame: &str) -> Option<(usize, Option<usize>)> {
    let text = plain(frame);
    let rest = text.split("Step ").nth(1)?;
    let mut numbers = rest
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty());
    let n = numbers.next()?.parse().ok()?;
    let m = rest
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .strip_prefix(" of ")
        .and_then(|tail| {
            tail.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .ok()
        });
    Some((n, m))
}

#[tokio::test]
async fn the_step_counter_never_jumps_and_the_total_is_fixed_once_known() {
    let dir = repo();
    let path = dir.path().to_str().unwrap().to_owned();
    let (ops, log) = FakeOps::new(facts());
    let mut rig = rig(Kind::FirstRun, Vec::new(), ops, log);
    let mut keys = first_run_keys(&path);
    keys.push("<enter>");
    let (result, screen) = rig.run(script(&keys)).await;
    result.unwrap();
    let steps: Vec<_> = screen.frames.iter().filter_map(|f| step_of(f)).collect();
    assert!(!steps.is_empty());
    // The first screen has no total: the master has not been asked yet.
    assert_eq!(steps.first().copied(), Some((1, None)), "{steps:?}");
    let totals: std::collections::BTreeSet<_> = steps.iter().filter_map(|(_, m)| *m).collect();
    assert_eq!(totals.len(), 1, "one total once known: {totals:?}");
    let mut seen: Vec<usize> = steps.iter().map(|(n, _)| *n).collect();
    seen.dedup();
    assert!(
        seen.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "no jumps: {seen:?}"
    );
}

#[tokio::test]
async fn cancelling_after_the_server_was_started_says_so_and_enter_keeps_going() {
    let (ops, log) = FakeOps::new(facts());
    let mut rig = rig(Kind::FirstRun, Vec::new(), ops, log);
    // Start the server, reach the device step, ask to cancel, press Enter.
    let (result, _) = rig.run(script(&["<enter>", "<esc>", "<enter>"])).await;
    result.unwrap_err();
    assert!(!rig.wizard.confirming_cancel(), "Enter must not confirm");
    assert!(rig.wizard.outcome().is_none());
    let note = rig.host.note();
    assert!(note.contains("hn-code server was started"), "{note}");
    assert!(note.contains("connected to the server"), "{note}");

    let (ops, log) = FakeOps::new(facts());
    let mut rig = super::rig(Kind::FirstRun, Vec::new(), ops, log);
    let (result, _) = rig.run(script(&["<enter>", "<esc>", "y"])).await;
    assert_eq!(result.unwrap(), Outcome::Cancelled);
}

#[tokio::test]
async fn a_policy_with_every_line_kept_changes_and_sends_nothing() {
    let mut set = facts();
    set.profiles.push(profile_row());
    set.projects.push(project_row("/code/app"));
    set.sessions.push(session_row());
    let (ops, log) = FakeOps::new(set);
    let mut rig = rig(Kind::Policy, vec![local_master(false)], ops, log);
    let (result, screen) = rig
        .run(script(&["<enter>", "<enter>", "<enter>", "<enter>"]))
        .await;
    assert_eq!(result.unwrap(), Outcome::Completed);
    assert!(rig.log().iter().all(|line| !line.starts_with("set_policy")));
    assert!(rig.log().iter().all(|line| line != "probe"));
    let last = plain(screen.frames.last().unwrap());
    assert!(last.contains("Nothing changed"), "{last}");
}

#[tokio::test]
async fn a_stopped_local_server_is_offered_a_restart_at_submit() {
    let dir = repo();
    let path = dir.path().to_str().unwrap().to_owned();
    let (mut ops, log) = FakeOps::new(facts());
    ops.down = 2;
    let mut rig = rig(Kind::FirstRun, Vec::new(), ops, log);
    // Review, the failed screen, Enter to start it and try again, then done.
    let mut keys = first_run_keys(&path);
    keys.extend(["<enter>", "<enter>"]);
    let (result, screen) = rig.run(script(&keys)).await;
    assert_eq!(result.unwrap(), Outcome::Completed);
    assert!(
        screen
            .frames
            .iter()
            .any(|f| plain(f).contains("is not running. Press Enter to start it"))
    );
    let log = rig.log();
    assert_eq!(
        log.iter()
            .filter(|line| line.starts_with("start_local"))
            .count(),
        2,
        "{log:?}"
    );
    assert_eq!(
        log.iter().filter(|l| l.starts_with("add_profile")).count(),
        1
    );
}

#[tokio::test]
async fn an_unreachable_remote_server_is_reported_not_started() {
    let mut remote = facts();
    remote.local = false;
    let (mut ops, log) = FakeOps::new(remote);
    ops.down = 1;
    let mut rig = rig(Kind::FirstRun, Vec::new(), ops, log);
    let mut keys = first_run_keys("/srv/app");
    keys.extend(["<enter>", "<enter>"]);
    let (result, screen) = rig.run(script(&keys)).await;
    assert_eq!(result.unwrap(), Outcome::Completed);
    assert!(
        screen
            .frames
            .iter()
            .any(|f| plain(f).contains("could not be reached"))
    );
    let starts = rig
        .log()
        .iter()
        .filter(|l| l.starts_with("start_local"))
        .count();
    assert_eq!(starts, 1, "only the first run's start: {:?}", rig.log());
}

#[test]
fn the_catalogue_is_sorted_with_aliases_last() {
    let mut models = vec![
        model("~x/latest", false),
        model("b/two", false),
        model("a/one", true),
    ];
    flow_model::sort(&mut models);
    let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["a/one", "b/two", "~x/latest"]);
}

#[tokio::test]
async fn policy_lists_tell_sessions_apart_and_use_plain_mode_names() {
    let mut set = facts();
    set.profiles.push(profile_row());
    set.projects.push(project_row("/code/app"));
    set.sessions.push(SessionLite {
        title: String::new(),
        created: "2026-12-01 09:30 UTC".to_owned(),
        ..session_row()
    });
    set.sessions.push(SessionLite {
        id: client_state::re_exports::SessionId::from_bytes([4; 16]),
        title: String::new(),
        created: "2026-11-30 17:05 UTC".to_owned(),
        ..session_row()
    });
    let (ops, log) = FakeOps::new(set);
    let mut rig = rig(Kind::Policy, vec![local_master(false)], ops, log);
    let (_, screen) = rig.run(script(&["<enter>"])).await;
    let all: String = screen.frames.iter().map(|f| plain(f)).collect();
    assert!(all.contains("started 2026-12-01 09:30 UTC"), "{all}");
    assert!(all.contains("started 2026-11-30 17:05 UTC"), "{all}");
    assert!(all.contains("Keep as it is (Answer questions)"), "{all}");
    assert!(!all.contains("(agent)") && !all.contains("(ask)"), "{all}");
}

fn context<'a>(
    masters: &'a [crate::commands::setup::flow::MasterChoice],
    facts: Option<&'a crate::commands::setup::facts::Facts>,
    repo: Option<&'a str>,
) -> Context<'a> {
    Context {
        kind: Kind::FirstRun,
        masters,
        facts,
        models: &[],
        local_models: &[],
        repo,
    }
}

#[test]
fn the_project_folder_defaults_to_the_repository_we_are_in_for_a_local_server() {
    let masters = [local_master(false)];
    let local = facts();
    let wants = |adjusts: &[Adjust]| {
        adjusts
            .iter()
            .any(|a| *a == Adjust::Text("project_path".to_owned(), "/code/app".to_owned()))
    };
    let answers = Answers::default();
    assert!(wants(&adjusts(
        &context(&masters, Some(&local), Some("/code/app")),
        &answers
    )));
    assert!(
        !wants(&adjusts(
            &context(&masters, None, Some("/code/app")),
            &answers
        )),
        "unknown server"
    );
    let mut remote = facts();
    remote.local = false;
    assert!(!wants(&adjusts(
        &context(&masters, Some(&remote), Some("/code/app")),
        &answers
    )));
    assert!(!wants(&adjusts(
        &context(&masters, Some(&local), None),
        &answers
    )));
}

#[tokio::test]
async fn a_finished_system_shows_a_summary_and_a_menu() {
    let mut set = facts();
    set.profiles.push(profile_row());
    set.projects.push(project_row("/code/app"));
    set.sessions.push(session_row());
    assert_eq!(
        overview::summary(&set),
        "This computer: 1 model, 1 project, 1 session."
    );
    assert!(!overview::lacks(&set));
    let mut wizard = overview::menu_wizard(&set);
    let mut terminal = tui_wizard::Terminal::new(super::Screen::default());
    let keys = script(&["<down>", "<down>", "<down>", "<down>", "<enter>"]);
    let outcome = drive(&mut wizard, &mut Idle, &mut { keys }, &mut terminal)
        .await
        .unwrap();
    assert_eq!(outcome, Outcome::Completed);
    assert_eq!(wizard.answers().choice("next"), Some("invite"));
    let first = plain(terminal.backend().frames.first().unwrap());
    assert!(
        first.contains("This computer: 1 model, 1 project, 1 session."),
        "{first}"
    );
    assert!(
        first.contains("Add a model") && first.contains("Nothing, I am done"),
        "{first}"
    );
    let mut empty = facts();
    empty.projects.clear();
    assert!(overview::lacks(&empty));
}

#[test]
fn the_data_directory_comes_from_the_flag_then_the_environment_then_the_default() {
    let default = || Ok(PathBuf::from("/default/master"));
    let resolve = |flag: Option<&str>, env: Option<&str>| {
        crate::commands::setup::resolve_data_dir(
            flag.map(PathBuf::from),
            env.map(PathBuf::from),
            default,
        )
        .unwrap()
    };
    assert_eq!(resolve(Some("/flag"), Some("/env")), PathBuf::from("/flag"));
    assert_eq!(resolve(None, Some("/env")), PathBuf::from("/env"));
    assert_eq!(resolve(Some(""), Some("/env")), PathBuf::from("/env"));
    assert_eq!(resolve(None, None), PathBuf::from("/default/master"));
}

#[cfg(target_os = "linux")]
#[test]
fn the_default_device_name_is_the_real_host_name() {
    let real = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
    let real: String = real.trim().chars().take(64).collect();
    assert_eq!(crate::config::default_device_name(), real);
}
