//! Python file access over a fake project and scratch folder.
use agent::{FileErrorKind, SubCallStatus, ToolStatus};

use crate::support::{Engine, Plan, ok, read_only, run, run_allowed};
use world::{Node, PROJECT, World, text};

mod listing;
pub mod world;
mod writes;

fn engine(nodes: &[(&str, Node)]) -> Engine {
    over(World::new(nodes))
}

fn over(world: World) -> Engine {
    Engine::new(|_, _| ok("")).with_files(world)
}

fn world(engine: &Engine) -> &World {
    engine.files.as_ref().unwrap()
}

/// Runs `code` to success and returns what it printed.
async fn printed(engine: &Engine, code: &str) -> String {
    let outcome = run(engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{outcome:?}");
    engine.printed()
}

#[tokio::test]
async fn files_are_read_as_in_python() {
    let engine = engine(&[
        ("src/a.txt", text("one\r\ntwo\n")),
        ("raw.bin", Node::File(vec![0, 255])),
        ("/data/scratch/note", text("kept")),
    ]);
    let code = r#"
import os
from pathlib import Path
with open("src/a.txt") as f:
    print([line.rstrip() for line in f])
print(open("src/a.txt", encoding="utf-8").read().splitlines())
print(Path("src/../src/./a.txt").read_text().splitlines())
print(Path("src/a.txt").read_bytes())
f = open("src/a.txt", "rb")
print(f.read(3), f.read(2), f.tell())
print(open("raw.bin", "rb").read())
print((SCRATCH / "note").read_text(), SCRATCH)
print(os.getcwd(), Path("src").resolve())
s = Path("src/a.txt").stat()
print(s.st_size, oct(s.st_mode), s.st_mtime)
print(oct(os.stat("src").st_mode))
print(os.path.exists("src"), Path("src").is_file(), Path("src").is_dir(), Path("none").exists())
print(Path("src/a.txt/below").exists())
"#;
    assert_eq!(
        printed(&engine, code).await,
        "['one', 'two']\n['one', 'two']\n['one', 'two']\nb'one\\r\\ntwo\\n'\n\
         b'one' b'\\r\\n' 5\nb'\\x00\\xff'\nkept /data/scratch\n/work/app /work/app/src\n\
         9 0o104644 1.5\n0o44644\nTrue False True False\nFalse\n"
    );
}

#[tokio::test]
async fn failures_are_the_python_exceptions() {
    for (kind, exception) in [
        (FileErrorKind::NotFound, "FileNotFoundError"),
        (FileErrorKind::Exists, "FileExistsError"),
        (FileErrorKind::IsDirectory, "IsADirectoryError"),
        (FileErrorKind::NotDirectory, "NotADirectoryError"),
        (FileErrorKind::Permission, "PermissionError"),
        (FileErrorKind::CrossDevice, "OSError"),
        (FileErrorKind::TooLarge, "OSError"),
        (FileErrorKind::NotUtf8, "UnicodeDecodeError"),
        (FileErrorKind::Other, "OSError"),
    ] {
        let mut world = World::new(&[]);
        world.failure = Some((kind, "because of this."));
        let engine = over(world);
        let code = "try:\n    open('a')\nexcept (OSError, ValueError) as error:\n    print(type(error).__name__, error)";
        assert_eq!(
            printed(&engine, code).await,
            format!("{exception} because of this.\n")
        );
    }
}

/// An uncaught error names the line and the reason; nothing else of the script runs.
#[tokio::test]
async fn an_uncaught_failure_is_located() {
    let engine = engine(&[]);
    let outcome = run(&engine, "x = 1\nopen('none.txt').read()\nprint('after')").await;
    let summary = outcome.summary();
    assert!(
        summary
            .starts_with("script.py:2:1: FileNotFoundError: '/work/app/none.txt' does not exist."),
        "{summary}"
    );
    assert_eq!(engine.printed(), "");
}

#[tokio::test]
async fn paths_outside_the_folders_are_refused_and_never_look_absent() {
    let engine = engine(&[]);
    for expression in [
        "open('/etc/hosts')",
        "open('../../etc/hosts')",
        "Path('/etc').exists()",
        "Path('/etc').is_dir()",
        "list(Path('/etc').iterdir())",
        "Path('/etc/hosts').read_text()",
        "(SCRATCH / '../other').read_text()",
        "(SCRATCH / '../other').write_text('x')",
        "Path('/etc/new').write_text('x')",
        "open('/etc/new', 'w')",
        "os.scandir('/etc')",
    ] {
        let code = format!(
            "import os\nfrom pathlib import Path\ntry:\n    {expression}\n    print('no error')\n\
             except PermissionError as error:\n    print(error)"
        );
        engine.output.lock().unwrap().clear();
        let said = printed(&engine, &code).await;
        assert!(
            said.ends_with("is outside the project and SCRATCH.\n"),
            "{expression}: {said}"
        );
    }
    assert!(world(&engine).asked.lock().unwrap().is_empty());
    assert!(engine.started().is_empty());
}

#[tokio::test]
async fn unusable_paths_and_modes_are_python_errors() {
    let engine = engine(&[("a", text("x"))]);
    for (expression, expected) in [
        ("open('')", "FileNotFoundError"),
        ("open('a\\0b')", "ValueError"),
        (
            "open('a/' * 3000)",
            "OSError the path is longer than 4096 bytes.",
        ),
        ("open('a', 'r+')", "ValueError update modes"),
        ("open('a').write('x')", "UnsupportedOperation"),
    ] {
        let code = format!(
            "try:\n    {expression}\nexcept (OSError, ValueError) as error:\n    \
             print(type(error).__name__, error)"
        );
        engine.output.lock().unwrap().clear();
        let said = printed(&engine, &code).await;
        assert!(said.starts_with(expected), "{expression}: {said}");
    }
}

/// A listing shows such a name with U+FFFD, and nothing takes that for the real one.
#[tokio::test]
async fn a_name_that_is_not_utf8_cannot_be_used_silently() {
    let engine = engine(&[("a", text("x"))]);
    let name = "caf\\ufffd.txt";
    for expression in [
        format!("open('{name}')"),
        format!("Path('{name}').is_file()"),
        format!("Path('{name}').write_text('x')"),
        format!("(SCRATCH / '{name}').write_text('x')"),
        format!("(SCRATCH / 'a').rename(SCRATCH / '{name}')"),
        format!("open(SCRATCH / '{name}', 'w')"),
        format!("(SCRATCH / '{name}').mkdir()"),
    ] {
        let code = format!(
            "from pathlib import Path\ntry:\n    {expression}\n    print('no error')\n\
             except OSError as error:\n    print(error)"
        );
        engine.output.lock().unwrap().clear();
        let said = printed(&engine, &code).await;
        assert!(
            said.contains("bytes that are not UTF-8"),
            "{expression}: {said}"
        );
    }
    assert!(engine.started().is_empty());
    assert_eq!(world(&engine).nodes.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn reading_works_and_writing_does_not_where_nothing_may_change() {
    let engine = over(World::new(&[("a", text("x")), ("/data/scratch/b", text("y"))]).read_only());
    for expression in [
        "Path('a').write_text('z')",
        "(SCRATCH / 'b').write_text('z')",
        "open(SCRATCH / 'b', 'a')",
        "open('a', 'w')",
        "(SCRATCH / 'b').unlink()",
        "(SCRATCH / 'c').mkdir()",
        "(SCRATCH / 'b').rename(SCRATCH / 'c')",
    ] {
        let code = format!(
            "from pathlib import Path\nprint(Path('a').read_text() + (SCRATCH / 'b').read_text())\n\
             try:\n    {expression}\nexcept PermissionError as error:\n    print(error)"
        );
        let outcome = run_allowed(&engine, &code, Default::default(), read_only()).await;
        assert_eq!(outcome.status(), &ToolStatus::Ok, "{outcome:?}");
        let said = std::mem::take(&mut *engine.output.lock().unwrap());
        assert_eq!(
            said,
            "xy\nfiles, also those in SCRATCH, cannot be changed in \"Answer questions\" mode.\n",
            "{expression}"
        );
    }
    assert!(engine.started().is_empty());
}

#[tokio::test]
async fn only_scratch_changes_where_a_plan_is_made() {
    let nodes = [("a", text("x")), ("/data/scratch/b", text("y"))];
    let engine = over(World::new(&nodes).scratch_only());
    let refusal = "PermissionError project files cannot be changed in \"Plan first\" mode. Write \
                   in SCRATCH instead.\n";
    for expression in [
        "Path('a').write_text('z')",
        "Path('a').write_bytes(b'\\xff')",
        "open('a', 'w')",
        "open('a', 'a')",
        "Path('a').unlink()",
        "Path('d').mkdir()",
        "Path('d').mkdir(exist_ok=True)",
        "Path('a').rename('b')",
        "Path('a').rename(SCRATCH / 'a')",
        "(SCRATCH / 'b').rename('b')",
    ] {
        let code = format!(
            "from pathlib import Path\ntry:\n    {expression}\nexcept OSError as error:\n    \
             print(type(error).__name__, error)"
        );
        let outcome = run_allowed(&engine, &code, Default::default(), read_only()).await;
        assert_eq!(outcome.status(), &ToolStatus::Ok, "{outcome:?}");
        let said = std::mem::take(&mut *engine.output.lock().unwrap());
        assert_eq!(said, refusal, "{expression}");
    }
    assert!(engine.started().is_empty());
    let code = r#"
(SCRATCH / "notes").mkdir()
plan = SCRATCH / "notes/plan.md"
plan.write_text("draft")
with open(plan, "a") as file:
    file.write(" two")
plan.rename(SCRATCH / "plan.md")
(SCRATCH / "b").unlink()
print((SCRATCH / "plan.md").read_text())
"#;
    let outcome = run_allowed(&engine, code, Default::default(), read_only()).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{outcome:?}");
    assert_eq!(engine.printed(), "draft two\n");
    assert_eq!(world(&engine).node("/work/app/a"), Some(text("x")));
}

/// No mode's text sends the model to commands that the mode refuses.
#[tokio::test]
async fn commands_are_suggested_only_where_they_run() {
    let code = "try:\n    open('caf\\ufffd.txt')\nexcept OSError as error:\n    print(error)";
    for (world, suggested) in [
        (World::new(&[]), true),
        (World::new(&[]).scratch_only(), false),
        (World::new(&[]).read_only(), false),
    ] {
        let said = printed(&over(world), code).await;
        assert!(said.contains("bytes that are not UTF-8"), "{said}");
        assert_eq!(said.contains("run_command"), suggested, "{said}");
    }
}

#[tokio::test]
async fn scratch_changes_at_once() {
    let engine = engine(&[]);
    let code = r#"
print((SCRATCH / "a.txt").write_text("å1"))
with open(SCRATCH / "a.txt", "a") as f:
    print(f.write("2"))
with open(SCRATCH / "b.bin", "wb") as f:
    print(f.write(b"abc"))
    f.seek(1)
    f.write(b"X")
(SCRATCH / "dir").mkdir()
(SCRATCH / "b.bin").rename(SCRATCH / "dir/c.bin")
(SCRATCH / "gone").write_bytes(b"\xff")
(SCRATCH / "gone").unlink()
with open(SCRATCH / "a.txt", "w") as f:
    f.write("new")
print(sorted(p.name for p in SCRATCH.iterdir()), (SCRATCH / "dir/c.bin").read_bytes())
"#;
    assert_eq!(
        printed(&engine, code).await,
        "2\n1\n3\n['a.txt', 'dir'] b'aXc'\n"
    );
    assert_eq!(
        world(&engine).node("/data/scratch/a.txt"),
        Some(text("new"))
    );
    assert!(engine.started().is_empty(), "no call was made");
}

/// Files stay usable next to calls, whose results wait until the script blocks.
#[tokio::test]
async fn file_requests_and_calls_mix() {
    let engine = engine(&[("a", text("x"))]);
    let code = r#"
import asyncio
async def one(name):
    found = await tools.read_file(path=name)
    return found["path"] + open("a").read()
pending = asyncio.gather(tools.read_file(path="p"), tools.read_file(path="q"))
store("k", open("a").read())
print(load("k"), open("a").read())
print([r["path"] for r in await pending])
print(await asyncio.gather(one("r"), one("s")))
"#;
    let said = printed(&engine, code).await;
    assert_eq!(said, "x x\n['p', 'q']\n['rx', 'sx']\n");
}

/// Without folders the helper has neither the name nor any file.
#[tokio::test]
async fn a_script_without_file_access_cannot_open_anything() {
    let engine = Engine::new(|_, _| ok(""));
    let code = "try:\n    open('a')\nexcept PermissionError:\n    print('refused')";
    assert_eq!(printed(&engine, code).await, "refused\n");
}

/// What preflight accepts and refuses follows what the interpreter does.
#[tokio::test]
async fn findings_about_files_are_true() {
    let engine = engine(&[("a", text("x\ny"))]);
    for code in [
        "with open('a') as f:\n    f.seek(0)\n    print([(n, s.strip()) for n, s in enumerate(f)])",
        "print([(n, s.strip()) for n, s in enumerate([line for line in open('a')])])",
    ] {
        engine.output.lock().unwrap().clear();
        assert_eq!(printed(&engine, code).await, "[(0, 'x'), (1, 'y')]\n");
    }
    // `Path` in the declarations is not a name of the script.
    for code in ["import shutil", "print(sorted(open('a')))", "Path('a')"] {
        engine.output.lock().unwrap().clear();
        let outcome = run(&engine, &format!("print('ran')\n{code}")).await;
        assert!(matches!(outcome.status(), ToolStatus::Error { .. }));
        assert_eq!(engine.printed(), "", "{code}: {outcome:?}");
    }
}

/// Skipping binary files works as in Python: the read fails, with a `ValueError` and no `OSError`.
#[tokio::test]
async fn text_that_is_not_utf8_is_a_decode_error() {
    let raw = Node::File(vec![b'a', 0xff]);
    let engine = engine(&[
        ("a.txt", text("fine")),
        ("b.bin", raw.clone()),
        ("/data/scratch/c", raw),
    ]);
    let code = r#"
from pathlib import Path
for path in [Path("a.txt"), Path("b.bin"), SCRATCH / "c"]:
    try:
        print(path.read_text())
    except UnicodeDecodeError:
        continue
for read in [lambda f: f.read(), lambda f: f.readline(), lambda f: [line for line in f]]:
    with open("b.bin") as f:
        try:
            read(f)
        except OSError:
            print("wrong")
        except ValueError as error:
            print(type(error).__name__, error, getattr(error, "reason", None))
print(open("b.bin", "rb").read(), Path("b.bin").read_bytes())
open("b.bin").read()
"#;
    let outcome = run(&engine, code).await;
    let line = "UnicodeDecodeError '/work/app/b.bin' is not UTF-8 text. None\n";
    assert_eq!(
        engine.printed(),
        format!("fine\n{}b'a\\xff' b'a\\xff'\n", line.repeat(3))
    );
    assert!(
        outcome
            .summary()
            .starts_with("script.py:17:1: UnicodeDecodeError: '/work/app/b.bin' is not"),
        "{outcome:?}"
    );
}
