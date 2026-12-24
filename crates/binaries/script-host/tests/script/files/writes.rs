//! Project files, which Python writes through governed `write` calls.
use std::time::Duration;

use super::*;

fn answering(plan: impl Fn(&str, &str) -> Plan + Send + Sync + 'static) -> Engine {
    Engine::new(plan).with_files(World::new(&[("a", text("x"))]))
}

#[tokio::test]
async fn write_text_is_a_write_call() {
    let engine = engine(&[]);
    let code = r#"
from pathlib import Path
print(Path("src/new.py").write_text("å = 1\r\n"))
print(Path("/work/app/b").write_bytes("å".encode()))
"#;
    assert_eq!(printed(&engine, code).await, "7\n2\n");
    assert_eq!(
        engine.started(),
        [
            r#"write {"content":"å = 1\r\n","path":"src/new.py"}"#,
            r#"write {"content":"å","path":"b"}"#
        ]
    );
    assert!(world(&engine).asked.lock().unwrap().is_empty());
}

/// A write inside `eval`, a function or a loop needs no proof that it is awaited.
#[tokio::test]
async fn a_write_is_never_left_behind() {
    let engine = engine(&[]);
    let code = r#"
from pathlib import Path
def save(name):
    Path(name).write_text(name)
for name in ["a", "b"]:
    save(name)
eval("Path('c').write_text('c')")
"#;
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{outcome:?}");
    assert_eq!(engine.started().len(), 3, "{outcome:?}");
}

#[tokio::test]
async fn other_changes_of_the_project_say_what_to_use() {
    let engine = engine(&[("a", text("x")), ("dir/b", text("y"))]);
    for (expression, expected) in [
        (
            "open('a', 'w')",
            "cannot open project file 'a' for writing. Use Path('a').write_text(text); it asks for approval if needed.",
        ),
        (
            "open('dir/b', 'ab')",
            "cannot append to project file 'dir/b'. Read it, add your text, then call Path('dir/b').write_text(text).",
        ),
        (
            "Path('new').mkdir()",
            "cannot create project folder 'new' from Python. write_text creates missing parent folders; for an empty folder use tools.run_command.",
        ),
        (
            "Path('new').mkdir(parents=True, exist_ok=True)",
            "cannot create project folder 'new' from Python. write_text creates missing parent folders; for an empty folder use tools.run_command.",
        ),
        (
            "Path('a').unlink()",
            "cannot delete or rename project files from Python. Use tools.run_command.",
        ),
        (
            "os.remove('a')",
            "cannot delete or rename project files from Python. Use tools.run_command.",
        ),
        (
            "Path('dir').rmdir()",
            "cannot delete or rename project files from Python. Use tools.run_command.",
        ),
        (
            "Path('a').rename('c')",
            "cannot delete or rename project files from Python. Use tools.run_command.",
        ),
        (
            "Path('a').replace(SCRATCH / 'c')",
            "cannot move files between SCRATCH and the project from Python. Use tools.run_command.",
        ),
        (
            "Path('a').write_bytes(b'\\xff')",
            "'a' would not be UTF-8 text. Write it to SCRATCH, then copy it with tools.run_command.",
        ),
    ] {
        let code = format!(
            "import os\nfrom pathlib import Path\ntry:\n    {expression}\n\
             except OSError as error:\n    print(error)"
        );
        engine.output.lock().unwrap().clear();
        assert_eq!(
            printed(&engine, &code).await,
            format!("{expected}\n"),
            "{expression}"
        );
    }
    assert!(engine.started().is_empty());
    let code = "from pathlib import Path\nPath('dir').mkdir(exist_ok=True)\nprint('fine')";
    engine.output.lock().unwrap().clear();
    assert_eq!(printed(&engine, code).await, "fine\n");
}

/// A refused argument check, a tool error and a busy project are errors the script may catch.
#[tokio::test]
async fn a_failed_write_can_be_caught() {
    for (plan, expected) in [
        (Plan::Refuse(agent::ErrorKind::InvalidRequest), "refused"),
        (Plan::End(SubCallStatus::Error), "because"),
        (Plan::End(SubCallStatus::WorkspaceBusy), "because"),
    ] {
        let engine = answering(move |_, _| plan.clone());
        let code = "from pathlib import Path\ntry:\n    Path('a').write_text('y')\n\
                    except OSError as error:\n    print(type(error).__name__, error)";
        let outcome = run(&engine, code).await;
        assert_eq!(engine.printed(), format!("OSError {expected}\n"));
        assert_eq!(outcome.status(), &ToolStatus::Ok);
        assert!(
            outcome.summary().contains(&format!(
                "1 call failed and the script went on: write a ({expected})"
            )),
            "{outcome:?}"
        );
    }
}

#[tokio::test]
async fn a_denied_write_ends_the_script_and_names_the_file() {
    for (status, reason) in [
        (SubCallStatus::Denied, "the user denied it"),
        (
            SubCallStatus::ApprovalTimedOut,
            "nobody approved it in time",
        ),
    ] {
        let engine = answering(move |_, _| Plan::End(status));
        let code = "from pathlib import Path\ntry:\n    Path('a').write_text('y')\n\
                    except BaseException:\n    pass\nprint('after')";
        let outcome = run(&engine, code).await;
        let summary = outcome.summary();
        assert!(
            summary.contains(&format!("\n'a' was not written: {reason}.")),
            "{summary}"
        );
        assert!(!summary.contains("did not await"), "{summary}");
        assert_eq!(engine.printed(), "");
    }
}

#[tokio::test]
async fn a_write_that_never_started_is_not_called_unawaited() {
    let engine = answering(|_, _| Plan::Refuse(agent::ErrorKind::Cancelled));
    let outcome = run(
        &engine,
        "from pathlib import Path\nPath('a').write_text('y')",
    )
    .await;
    let summary = outcome.summary();
    assert_eq!(outcome.status(), &ToolStatus::Cancelled);
    assert!(
        summary.contains("'a' was not written: the script ended first."),
        "{summary}"
    );
    assert!(!summary.contains("did not await"), "{summary}");
}

#[tokio::test]
async fn a_write_waits_for_no_running_command() {
    let slow = Duration::from_millis(300);
    let engine = answering(move |name, _| match name {
        "run_command" => Plan::Ok(String::new(), slow),
        _ => ok(""),
    });
    let code = r#"
import asyncio
from pathlib import Path
async def save():
    await tools.read_file(path="a")
    try:
        Path("a").write_text("y")
    except OSError as error:
        print(error)
await asyncio.gather(tools.run_command(command="make"), save())
print(Path("a").write_text("y"))
"#;
    let said = printed(&engine, code).await;
    assert_eq!(
        said,
        "cannot write 'a' while tools.run_command from this script is unfinished. Await it first.\n1\n"
    );
    assert_eq!(
        engine.started().last().unwrap(),
        r#"write {"content":"y","path":"a"}"#
    );
    assert_eq!(engine.started().len(), 3);
}

/// Escapes can make text larger than any call may be; the script learns which limit it is.
#[tokio::test]
async fn text_that_grows_too_large_is_refused_before_a_call() {
    let engine = engine(&[]);
    let code = r#"
from pathlib import Path
for path, text in [("a", "\x01" * 2_000_000), (SCRATCH / "a", "\x01" * 2_000_000), ("b", "y" * 4_194_305)]:
    try:
        print(Path(path).write_text(text))
    except OSError as error:
        print(error)
"#;
    assert_eq!(
        printed(&engine, code).await,
        "the text for 'a' is too large once encoded. Write it to SCRATCH and copy it with \
         tools.run_command.\n2000000\n4194305\n"
    );
    // The size of a file is the tool's to judge.
    assert_eq!(engine.started().len(), 1);
}
