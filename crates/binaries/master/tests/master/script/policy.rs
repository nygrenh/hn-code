//! Modes, denial and approval of the calls inside a script.
use serde_json::json;

use super::world::{Defaults, World};
use crate::tools::text;

#[tokio::test(flavor = "multi_thread")]
async fn read_only_modes_refuse_every_way_to_change_something() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("ask").await;
    for mode in ["ask", "plan"] {
        for code in [
            "await tools.write(path='made', content='x')",
            "await tools.run_command(command='touch made')",
            "await getattr(tools, 'write')(path='made', content='x')",
            "from typing import Any\nany_tools: Any = tools\nawait any_tools.write(path='made', content='x')",
        ] {
            world.model.script(code);
            let turn = world.turn_with(&session, &["--mode", mode]).await;
            assert_eq!(
                turn.finished()["outcome"],
                "completed",
                "{mode} {code}: {turn:?}"
            );
            let told = world.model.last_result();
            assert!(
                told.contains("write") || told.contains("run_command"),
                "{told}"
            );
        }
        for (tool, args) in [
            ("write", json!({ "path": "made", "content": "x" })),
            ("run_command", json!({ "command": "touch made" })),
        ] {
            world.model.call(tool, &args);
            let turn = world.turn_with(&session, &["--mode", mode]).await;
            assert_eq!(
                turn.finished()["outcome"],
                "completed",
                "{mode} {tool}: {turn:?}"
            );
        }
    }
    let history = world.history(&session).await;
    let mut children = history.children().into_iter();
    assert!(
        children.all(|statuses| statuses["ok"].is_null()),
        "{history:?}"
    );
    assert_eq!(world.asked(&session).await, 0, "nobody is asked");
    assert!(!world.exists("made"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prompt_declares_the_calls_of_the_mode_and_no_others() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    for (mode, changes) in [("ask", false), ("plan", false), ("agent", true)] {
        world.turn_with(&session, &["--mode", mode]).await;
        let system = world.model.last_request()["messages"][0].to_string();
        for name in ["read_file", "search", "find_files"] {
            let declared = system.contains(&format!("async def {name}("));
            assert!(declared, "{mode} {name}: {system}");
        }
        for name in ["edit", "write", "run_command"] {
            let declared = system.contains(&format!("async def {name}("));
            assert_eq!(declared, changes, "{mode} {name}: {system}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denied_call_ends_the_script_even_if_it_catches_everything() {
    let world = World::new(Defaults::Ask).await;
    let session = world.session("agent").await;
    let code = r#"
print((await tools.read_file(path="README"))["text"])
try:
    await tools.write(path="first", content="x")
except BaseException:
    pass
await tools.write(path="second", content="x")
"#;
    world.start(&session, code).await;
    let approval = world.approval(&session).await;
    assert_eq!(approval["tool"], "write", "{approval}");
    let id = text(&approval, &["approval"]);
    let deny = ["deny", &session, &id, "--reason", "not in this folder"];
    let denied = world.dirs.cli(&deny, "").await;
    assert_eq!(denied.code, 0, "{denied:?}");
    let turn = world.finished(&session, 1).await;
    assert_eq!(turn.finished()["outcome"], "completed", "{turn:?}");
    assert!(!world.exists("first") && !world.exists("second"));
    assert_eq!(world.asked(&session).await, 1);
    let told = world.model.last_result();
    assert!(told.contains("not in this folder"), "{told}");
    assert!(told.contains("hello"), "earlier output is kept: {told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remembered_approval_covers_the_next_call_of_the_same_script() {
    let world = World::new(Defaults::Ask).await;
    let session = world.session("agent").await;
    let code = r#"
await tools.run_command(command="touch one")
await tools.run_command(command="touch two")
await tools.write(path="three", content="x")
print("finished")
"#;
    world.start(&session, code).await;
    let first = world.approval(&session).await;
    assert_eq!(first["tool"], "run_command", "{first}");
    assert!(!world.exists("one"), "nothing runs before the answer");
    let id = text(&first, &["approval"]);
    let remember = [
        "approve",
        &session,
        &id,
        "--remember",
        "run_command:run_process",
    ];
    let approved = world.dirs.cli(&remember, "").await;
    assert_eq!(approved.code, 0, "{approved:?}");
    // The rule covers the second command, not the write.
    let next = world.approval(&session).await;
    assert_eq!(next["tool"], "write", "{next}");
    assert!(world.exists("one") && world.exists("two") && !world.exists("three"));
    let id = text(&next, &["approval"]);
    assert_eq!(
        world.dirs.cli(&["approve", &session, &id], "").await.code,
        0
    );
    let turn = world.finished(&session, 1).await;
    assert_eq!(turn.finished()["outcome"], "completed", "{turn:?}");
    assert_eq!(world.asked(&session).await, 2);
    assert!(world.exists("three"));
    assert!(world.model.last_result().contains("finished"));
}
