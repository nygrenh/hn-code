//! Listings, walks and globs over one tree of the master.
use agent::{FileKind, FileTree, TreeEntry, TreeFolder};

use super::*;

fn tree() -> Engine {
    engine(&[
        ("src/a.rs", text("a")),
        ("src/deep/b.rs", text("b")),
        ("src/deep/c.txt", text("c")),
        ("README.md", text("r")),
        ("link", Node::Link(format!("{PROJECT}/src/deep"))),
        ("broken", Node::Link(format!("{PROJECT}/none"))),
    ])
}

#[tokio::test]
async fn walks_and_globs_match_python() {
    let code = r#"
import os
from pathlib import Path
for top, folders, files in os.walk("."):
    folders.sort()
    print(top, folders, sorted(files))
print(sorted(os.listdir("src")))
print(sorted(e.name for e in os.scandir(".") if e.is_symlink()))
print(sorted(map(str, Path("src").rglob("*.rs"))))
print(sorted(map(str, Path(".").glob("*/*.rs"))))
print(sorted(map(str, Path(".").glob("**/deep/*"))))
print(list(Path(".").glob("README.md")), list(Path(".").glob("none")), list(Path(".").glob("broken")))
print(list(Path(".").glob("src/")), list(Path("none").glob("*")))
print(sorted(p.name for p in Path("src").iterdir()))
print(Path("link").is_symlink(), Path("link").resolve(), Path("broken").exists())
"#;
    assert_eq!(
        printed(&tree(), code).await,
        "\
. ['link', 'src'] ['README.md', 'broken']
./src ['deep'] ['a.rs']
./src/deep [] ['b.rs', 'c.txt']
['a.rs', 'deep']
['broken', 'link']
['src/a.rs', 'src/deep/b.rs']
['link/b.rs', 'src/a.rs']
['src/deep/b.rs', 'src/deep/c.txt']
[PosixPath('README.md')] [] [PosixPath('broken')]
[PosixPath('src')] []
['a.rs', 'deep']
True /work/app/src/deep False
"
    );
}

/// `os.walk` drops `OSError`, so a refused listing must not look like an empty folder.
#[tokio::test]
async fn a_listing_over_a_limit_is_never_empty() {
    for expression in [
        "list(os.walk('.'))",
        "list(Path('.').rglob('*'))",
        "list(os.scandir('.'))",
        "os.listdir('.')",
    ] {
        let mut world = World::new(&[]);
        world.failure = Some((FileErrorKind::TooLarge, "has more than 250,000 entries."));
        let engine = over(world);
        let code = format!("import os\nfrom pathlib import Path\nprint({expression})");
        let outcome = run(&engine, &code).await;
        assert!(
            outcome.summary().contains("has more than 250,000 entries."),
            "{expression}: {outcome:?}"
        );
        assert_eq!(engine.printed(), "", "{expression}");
    }
}

#[tokio::test]
async fn walking_outside_the_folders_raises() {
    let engine = tree();
    for expression in ["list(os.walk('/etc'))", "list(Path('/etc').glob('*'))"] {
        let code = format!("import os\nfrom pathlib import Path\nprint({expression})");
        let outcome = run(&engine, &code).await;
        assert!(
            outcome
                .summary()
                .contains("RuntimeError: '/etc' is outside the project and SCRATCH."),
            "{outcome:?}"
        );
    }
}

/// `folders` folders of `files` files each, with names of usual length.
fn large(folders: usize, files: usize) -> FileTree {
    let entry = |name: String, kind| TreeEntry {
        name,
        kind,
        is_link: false,
    };
    let names = (0..folders).map(|folder| format!("some_package_{folder:04}"));
    let root = TreeFolder {
        path: String::new(),
        entries: names
            .clone()
            .map(|name| entry(name, FileKind::Folder))
            .collect(),
    };
    let below = names.map(|path| TreeFolder {
        path,
        entries: (0..files)
            .map(|file| entry(format!("some_module_name_{file:04}.py"), FileKind::File))
            .collect(),
    });
    FileTree {
        folders: std::iter::once(root).chain(below).collect(),
    }
}

/// The largest listing the master gives fits the helper's memory.
#[tokio::test]
async fn the_largest_tree_can_be_walked_and_searched() {
    for code in [
        "import os\nprint(sum(len(files) for _, _, files in os.walk('.')))",
        "from pathlib import Path\nprint(sum(1 for _ in Path('.').rglob('*.py')))",
    ] {
        let mut world = World::new(&[]);
        world.tree = Some(large(1000, 249));
        let engine = over(world);
        let started = std::time::Instant::now();
        assert_eq!(printed(&engine, code).await, "249000\n");
        eprintln!("{:?} for {code}", started.elapsed());
    }
}

#[tokio::test]
async fn names_too_long_for_one_answer_are_an_error() {
    let mut world = World::new(&[]);
    let mut tree = large(1, 140_000);
    for entry in &mut tree.folders[1].entries {
        entry.name = format!("{:0>250}", entry.name);
    }
    world.tree = Some(tree);
    let engine = over(world);
    let outcome = run(&engine, "import os\nprint(os.listdir('.'))").await;
    assert!(
        outcome.summary().contains("are too long to list at once"),
        "{outcome:?}"
    );
}

/// A pattern whose matching explodes ends by a limit, not by losing the helper.
#[tokio::test]
async fn an_exploding_pattern_ends_with_an_error() {
    let mut world = World::new(&[]);
    world.tree = Some(large(200, 50));
    let engine = over(world);
    let pattern = "*/../".repeat(40);
    let code = format!("from pathlib import Path\nprint(len(list(Path('.').glob('{pattern}*'))))");
    let outcome = run(&engine, &code).await;
    let summary = outcome.summary();
    assert!(!summary.contains("engine"), "{summary}");
    assert_ne!(outcome.status(), &ToolStatus::Cancelled);
}

/// Very long paths still pass the memory limit, and the report says so.
#[tokio::test]
async fn a_listing_beyond_the_memory_limit_is_named() {
    let mut tree = large(1000, 240);
    let name = "n".repeat(250);
    let above = vec![name.as_str(); 14].join("/");
    for folder in &mut tree.folders {
        folder.path = format!("{above}/{}", folder.path)
            .trim_end_matches('/')
            .to_owned();
    }
    let chain = (0..14).map(|depth| TreeFolder {
        path: vec![name.as_str(); depth].join("/"),
        entries: vec![TreeEntry {
            name: name.clone(),
            kind: FileKind::Folder,
            is_link: false,
        }],
    });
    tree.folders.extend(chain);
    for expression in ["list(os.walk('.'))", "list(Path('.').rglob('*'))"] {
        let mut world = World::new(&[]);
        world.tree = Some(tree.clone());
        let engine = over(world);
        let code = format!("import os\nfrom pathlib import Path\nfound = {expression}\nprint(1)");
        let outcome = run(&engine, &code).await;
        let summary = outcome.summary();
        assert!(summary.contains("memory"), "{expression}: {summary}");
        assert_eq!(engine.printed(), "", "{expression}");
    }
}
