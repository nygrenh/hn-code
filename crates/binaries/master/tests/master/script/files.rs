//! Files of a script: the real helper, engine, file service and approvals together.
use std::fs;

use super::world::{Defaults, World};
use crate::tools::text;

/// Runs each expression and prints the exception it raises.
fn attempts(expressions: &[&str]) -> String {
    let calls = expressions
        .iter()
        .map(|expression| format!("    lambda: {expression},\n"))
        .collect::<String>();
    format!(
        "from pathlib import Path\nfor attempt in [\n{calls}]:\n    try:\n        attempt()\n        \
         print('no error')\n    except (OSError, ValueError) as error:\n        \
         print(type(error).__name__, error)\n"
    )
}

/// Every line of `told` must appear in order in what the model was told.
fn assert_told(told: &str, lines: &[&str]) {
    let mut rest = told;
    for line in lines {
        (_, rest) = rest
            .split_once(line)
            .unwrap_or_else(|| panic!("missing {line:?} in order:\n{told}"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_reads_lists_and_uses_scratch() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    fs::create_dir(world.repo.join("src")).unwrap();
    fs::write(world.repo.join("src/a.py"), "one\r\ntwo\n").unwrap();
    fs::write(world.repo.join("raw.bin"), [b'a', 0xff]).unwrap();
    let code = r#"
import os
from pathlib import Path
print(open("src/a.py").read().splitlines(), Path("src/a.py").stat().st_size)
print(sorted(os.listdir(".")))
print([(top, sorted(files)) for top, _, files in os.walk("src")])
print(list(Path(".").rglob("*.py")))
for name in ["raw.bin", "src/a.py"]:
    try:
        print("text", len(Path(name).read_text()))
    except UnicodeDecodeError as error:
        print("skipped", error)
(SCRATCH / "note").write_text("from python")
done = await tools.run_command(command='cat "$HN_CODE_SCRATCH/note"; printf shell > "$HN_CODE_SCRATCH/back"')
print(done["output"], (SCRATCH / "back").read_text())
"#;
    // The shell variable needs a POSIX shell.
    #[cfg(windows)]
    let code = code.split_once("done =").unwrap().0;
    let told = world.script(&session, code).await;
    assert_told(
        &told,
        &[
            "['one', 'two'] 9\n",
            "['README', 'raw.bin', 'src']\n",
            "[('src', ['a.py'])]\n",
            "[PosixPath('src/a.py')]\n",
            "skipped 'raw.bin' is not UTF-8 text: byte 0xff in position 1. Use read_bytes().\n",
            // Unlike `open`, `read_text` keeps `\r\n`, so text written back keeps its line ends.
            "text 9\n",
        ],
    );
    if cfg!(unix) {
        assert_told(&told, &["from python shell\n"]);
    }
    assert!(!world.exists("note"), "scratch is outside the project");
    // The folder is kept for later scripts.
    let told = world
        .script(&session, "print((SCRATCH / 'note').read_text())")
        .await;
    assert_told(&told, &["from python\n"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_path_or_link_leads_out_of_the_project() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let secret = world.dirs.path().join("secret");
    fs::write(&secret, "kept from scripts").unwrap();
    let config = world.read(".git/config");
    let mut expressions = vec![
        "open(\"../secret\").read()",
        "Path(\"../secret\").write_text(\"x\")",
        "open(\".git/config\").read()",
        "Path(\".git/config\").write_text(\"x\")",
        "Path(\".git\").exists()",
        "(SCRATCH / \"../../master.db\").read_bytes()",
    ];
    if cfg!(unix) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(world.dirs.path(), world.repo.join("link")).unwrap();
        expressions.extend([
            "open(\"link/secret\").read()",
            "Path(\"link/secret\").write_text(\"x\")",
            "Path(\"link/new\").write_text(\"x\")",
        ]);
    }
    let told = world.script(&session, &attempts(&expressions)).await;
    assert!(!told.contains("no error"), "{told}");
    assert!(!told.contains("kept from scripts"), "{told}");
    let refused = told
        .lines()
        .filter(|line| line.starts_with("PermissionError ") || line.starts_with("OSError "))
        .count();
    assert_eq!(refused, expressions.len(), "{told}");
    assert_eq!(fs::read_to_string(&secret).unwrap(), "kept from scripts");
    assert_eq!(world.read(".git/config"), config);
    assert!(!world.dirs.path().join("new").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_changed_since_it_was_read_is_not_overwritten() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    fs::write(world.repo.join("a.txt"), "old").unwrap();
    let code = r#"
from pathlib import Path
file = Path("a.txt")
file.read_text()
await tools.run_command(command="echo theirs> a.txt")
try:
    file.write_text("mine")
except OSError as error:
    print(error)
print(file.read_text().strip())
print(file.write_text("mine"))
"#;
    let told = world.script(&session, code).await;
    assert_told(
        &told,
        &[
            "'a.txt' changed after it was last read in this conversation. Read the whole file",
            "theirs\n",
            "4\n",
        ],
    );
    assert_eq!(world.read("a.txt"), "mine");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_of_the_user_between_two_scripts_is_not_overwritten() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    fs::write(world.repo.join("a.txt"), "old").unwrap();
    let read = "from pathlib import Path\nprint(Path('a.txt').read_text())";
    assert_told(&world.script(&session, read).await, &["old\n"]);
    fs::write(world.repo.join("a.txt"), "theirs").unwrap();
    let code = r#"
from pathlib import Path
try:
    Path("a.txt").write_text("mine")
except OSError as error:
    print(error)
print(Path("a.txt").read_text())
"#;
    let told = world.script(&session, code).await;
    let refused =
        "'a.txt' changed after it was last read in this conversation. Read the whole file";
    assert_told(&told, &[refused, "theirs\n"]);
    let code = "from pathlib import Path\nprint(Path('a.txt').write_text('mine'))";
    assert_told(&world.script(&session, code).await, &["4\n"]);
    assert_eq!(world.read("a.txt"), "mine");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_write_waits_for_its_approval() {
    let world = World::new(Defaults::Ask).await;
    let session = world.session("agent").await;
    fs::write(world.repo.join("a.txt"), "old").unwrap();
    for (turn, answer) in ["approve", "deny"].into_iter().enumerate() {
        let before = world.read("a.txt");
        let code = format!(
            "from pathlib import Path\ntry:\n    print(Path('a.txt').write_text('{answer}'))\n\
             except BaseException:\n    print('caught')\nprint('went on')"
        );
        world.start(&session, &code).await;
        let row = world.approval(&session).await;
        assert_eq!(row["tool"], "write", "{row}");
        assert_eq!(world.read("a.txt"), before, "nothing before the answer");
        let id = text(&row, &["approval"]);
        let answered = world.dirs.cli(&[answer, &session, &id], "").await;
        assert_eq!(answered.code, 0, "{answered:?}");
        world.finished(&session, turn + 1).await;
        let told = world.model.last_result();
        if answer == "approve" {
            assert_told(&told, &["7\nwent on\n"]);
        } else {
            assert_told(&told, &["'a.txt' was not written: the user denied it."]);
            assert!(!told.contains("caught") && !told.contains("went on"));
        }
        assert_eq!(world.read("a.txt"), "approve");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_changes_no_file_and_planning_only_scratch() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    fs::write(world.repo.join("a.txt"), "project").unwrap();
    let kept = "(SCRATCH / 'kept').write_text('scratch')";
    world.script(&session, kept).await;
    let changes = [
        "Path('made').write_text('x')",
        "Path('a.txt').write_text('x')",
        "open('a.txt', 'w')",
        "(SCRATCH / 'made').write_text('x')",
        "open(SCRATCH / 'kept', 'a')",
        "(SCRATCH / 'kept').unlink()",
    ];
    let read = "print(Path('a.txt').read_text(), (SCRATCH / 'kept').read_text())\n";
    // The reads come first: in plan mode the last change takes the file away.
    let code = format!("from pathlib import Path\n{read}{}", attempts(&changes));
    let nothing = "files, also those in SCRATCH, cannot be changed in \"Answer questions\" mode.";
    let project =
        "project files cannot be changed in \"Plan first\" mode. Write in SCRATCH instead.";
    for (mode, refusal, refused) in [("ask", nothing, changes.len()), ("plan", project, 3)] {
        world.model.script(&code);
        let turn = world.turn_with(&session, &["--mode", mode]).await;
        assert_eq!(turn.finished()["outcome"], "completed", "{mode}: {turn:?}");
        let told = world.model.last_result();
        let refusal = format!("PermissionError {refusal}\n");
        assert_eq!(told.matches(&refusal).count(), refused, "{told}");
        assert_told(&told, &["project scratch\n"]);
    }
    assert!(!world.exists("made"));
    assert_eq!(world.read("a.txt"), "project");
}
