//! A project's captured environment end to end, with a program that answers as Nix does.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::{Value, json};

use super::world::{Defaults, World};
use crate::{
    common::{Dirs, MASTER_EXE, Run},
    tools::{git, text},
};

/// The answer of `print-dev-env` for a shell with one tool and one variable.
fn shell(tools: &Path) -> String {
    let variable = |value: &str| json!({ "type": "exported", "value": value });
    json!({ "variables": {
        "CC": variable("pinned-cc"),
        "PATH": variable(tools.to_str().unwrap()),
        "UNNAMED": variable("not kept"),
    }})
    .to_string()
}

/// Some path that is in the store already; the fake shell's profile points at it.
fn store_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .filter_map(|directory| fs::canonicalize(directory.join("bash")).ok())
        .find(|program| program.starts_with("/nix/store") && program.ends_with("bin/bash"))
        .and_then(|program| Some(program.ancestors().nth(2)?.to_owned()))
}

fn program(path: &Path, body: &str) {
    let text = path.with_extension("text");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&text, format!("#!/bin/sh\n{body}\n")).unwrap();
    // Copied by a child: a file this process wrote may still be open in a fork.
    let status = Command::new("install")
        .args(["-m", "755"])
        .args([&text, path])
        .status();
    assert!(status.unwrap().success());
}

/// A master that finds a fake `nix`. It only links to `store`; no root is registered.
async fn world(store: &Path) -> World {
    let dirs = Dirs::new();
    let tools = dirs.path().join("shell");
    program(&tools.join("pinned-tool"), "echo \"tool of $CC\"");
    let shell = shell(&tools);
    let store = store.display();
    let nix = format!(
        r#"case "$*" in
  *--version) echo 'nix (Nix) 2.34.6';;
  *'store add'*) echo {store};;
  *path-info*) echo {store};;
  *print-dev-env*)
    while [ "$1" != --profile ]; do shift; done
    ln -s {store} "$2"
    cat <<'SHELL'
{shell}
SHELL
    ;;
  *) echo 'error: unexpected call' >&2; exit 1;;
esac"#
    );
    program(&dirs.programs().join("nix"), &nix);
    World::in_dirs(dirs, Path::new(MASTER_EXE), Defaults::Ask).await
}

fn commit(world: &World, flake: &str) {
    fs::write(world.repo.join("flake.nix"), flake).unwrap();
    git(&world.repo, &["add", "flake.nix"]);
    let author = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    git(
        &world.repo,
        &[&author[..], &["commit", "-q", "-m", "flake"]].concat(),
    );
}

async fn env(world: &World, action: &str, more: &[&str]) -> Run {
    let mut arguments = vec!["--json", "projects", "env", action, &world.project];
    arguments.extend(more);
    world.dirs.cli(&arguments, "").await
}

/// Runs the tool in a script; `answers` are the approvals it needs.
async fn tool(world: &World, session: &str, answers: &[&[&str]]) -> String {
    let code = r#"
try:
    ran = await tools.run_command(command="pinned-tool")
    print(ran["exit_code"], ran["output"])
except Exception as error:
    print("refused:", error)
"#;
    let turns = world.history(session).await.of("turn_finished").len();
    world.start(session, code).await;
    for flags in answers {
        let asked = world.approval(session).await;
        let id = text(&asked, &["approval"]);
        let mut approve = vec!["approve", session, &id];
        approve.extend(*flags);
        let approved = world.dirs.cli(&approve, "").await;
        assert_eq!(approved.code, 0, "{approved:?}");
    }
    let turn = world.finished(session, turns + 1).await;
    assert_eq!(turn.finished()["outcome"], "completed", "{turn:?}");
    world.model.last_result()
}

const REMEMBER: &[&str] = &["--remember", "run_command:run_process"];

#[tokio::test(flavor = "multi_thread")]
async fn a_captured_environment_reaches_scripts_until_its_source_changes_or_it_is_cleared() {
    let Some(store) = store_path() else {
        eprintln!("skipped: needs a bash of the nix store on PATH");
        return;
    };
    let mut world = world(&store).await;
    commit(&world, "{ outputs = _: { }; }");
    let session = world.session("agent").await;

    // The baseline neither has the tool nor lends its remembered rule to a capture.
    let told = tool(&world, &session, &[REMEMBER]).await;
    assert!(told.contains("127"), "{told}");
    let configured = env(&world, "configure", &[]).await.json();
    assert_eq!(configured["status"], "baseline", "{configured}");
    let reviewed = env(&world, "inspect", &[]).await.json();
    assert_eq!(reviewed["files"], json!(["flake.nix"]), "{reviewed}");
    let source = text(&reviewed, &["source"]);

    let other = "0".repeat(64);
    let refused = env(&world, "capture", &[&other]).await;
    assert_eq!(refused.code, 8, "not the reviewed source: {refused:?}");
    assert!(refused.stdout.contains("source_changed"), "{refused:?}");
    let captured = env(&world, "capture", &[&source]).await.json();
    assert_eq!(captured["status"], "baseline", "a capture is not used yet");
    let capture = &captured["environment"]["captured"];
    assert_eq!(capture["variables"], json!(["CC", "PATH"]), "{capture}");
    let identity = text(capture, &["environment"]);
    let told = tool(&world, &session, &[]).await;
    assert!(told.contains("127"), "{told}");

    let active = env(&world, "activate", &[&identity]).await.json();
    assert_eq!(active["status"], "ready", "{active}");
    assert_eq!(active["source"], "current", "{active}");
    let told = tool(&world, &session, &[REMEMBER]).await;
    assert!(told.contains("0 tool of pinned-cc"), "{told}");
    let told = tool(&world, &session, &[]).await;
    assert!(told.contains("0 tool of pinned-cc"), "remembered: {told}");
    let rules = env(&world, "show", &["--rules"]).await.json();
    let rules = rules["inactive_rules"].as_array().unwrap();
    assert_eq!(rules.len(), 1, "{rules:?}");
    assert_eq!(rules[0]["environment"], Value::Null, "{rules:?}");

    // It outlives the master, and one uncommitted edit makes it stale.
    world.stop().await;
    world.restart().await;
    let told = tool(&world, &session, &[]).await;
    assert!(told.contains("0 tool of pinned-cc"), "restarted: {told}");
    fs::write(world.repo.join("flake.nix"), "{ outputs = _: { a = 1; }; }").unwrap();
    let told = tool(&world, &session, &[]).await;
    assert!(told.contains("refused:"), "{told}");
    assert!(!told.contains("tool of"), "{told}");
    assert!(told.to_lowercase().contains("environment"), "{told}");
    let stale = env(&world, "show", &[]).await.json();
    assert_eq!(stale["source"], "changed", "{stale}");

    // Cleared, the baseline and its own remembered rule apply again.
    let cleared = env(&world, "clear", &[]).await;
    assert_eq!(cleared.code, 0, "{cleared:?}");
    let told = tool(&world, &session, &[]).await;
    assert!(told.contains("127"), "{told}");
    world.stop().await;
}
