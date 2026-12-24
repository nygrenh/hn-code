//! Commands in and around the session's scratch folder.
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

use agent::{PolicySubject, ToolArgs, ToolRegistry, ToolStatus};
use serde_json::{Value, json};

use crate::fixtures::{Fixture, symlink};

struct World {
    fixture: Fixture,
    scratch: PathBuf,
}

impl World {
    fn new() -> Self {
        let fixture = Fixture::with_scratch();
        let scratch = fixture.scratch.clone().expect("scratch");
        fs::create_dir(&scratch).expect("scratch");
        fs::write(scratch.join("x.py"), "").expect("script");
        fixture.write("tool.py", "");
        fixture.write("sub/tool.py", "");
        Self { fixture, scratch }
    }

    async fn prepare(&self, command: &str, cwd: &str) -> ToolArgs {
        let args = json!({ "command": command, "cwd": cwd }).to_string();
        let prepared = self.fixture.prepare("run_command", &args).await;
        prepared.unwrap_or_else(|error| panic!("{command} in {cwd}: {error}"))
    }

    fn subject(&self, args: &ToolArgs) -> PolicySubject {
        let tool = self.fixture.registry.get("run_command").expect("tool");
        tool.policy_subject(args)
    }

    async fn asks(&self, command: &str, cwd: &str) -> bool {
        let args = self.prepare(command, cwd).await;
        let marked: Value = serde_json::from_str(args.as_str()).expect("json");
        let subject = self.subject(&args);
        let opaque = subject == PolicySubject::from_opaque_command(command);
        assert_ne!(opaque, subject.argv().is_some(), "{command}");
        if marked.get("uses_scratch") == Some(&json!(true)) {
            assert!(opaque, "{command}");
        }
        opaque
    }
}

#[tokio::test]
async fn every_spelling_of_scratch_makes_a_command_ask() {
    let world = World::new();
    let scratch = world.scratch.display().to_string();
    let root = world.fixture.root();
    symlink(&world.scratch, &root.join("dir-link"));
    symlink(&world.scratch.join("x.py"), &root.join("file-link"));
    symlink(&root.join("file-link"), &root.join("second-link"));
    symlink(&world.scratch.join("later.py"), &root.join("dangling"));
    symlink(&root.join("tool.py"), &world.scratch.join("back"));
    symlink(&world.scratch.join("back"), &root.join("through"));
    let alias = root.with_file_name("alias");
    symlink(&world.scratch, &alias);
    let alias = alias.display();
    for (command, cwd) in [
        (format!("python3 {scratch}/x.py"), ""),
        (format!("python3 {scratch}"), ""),
        (format!("python3 {scratch}/not-yet.py"), ""),
        (format!("python3 {alias}/x.py"), ""),
        (
            format!("python3 {}/sub/../../scratch/x.py", root.display()),
            "",
        ),
        (format!("python3 -I{scratch}/lib tool.py"), ""),
        (format!("python3 tool.py --opt={scratch}/x.py"), ""),
        (format!("{scratch}/run"), ""),
        ("python3 ../scratch/x.py".to_owned(), ""),
        ("python3 ../scratch".to_owned(), ""),
        ("python3 ../../scratch/x.py".to_owned(), "sub"),
        ("python3 sub/../../scratch/x.py".to_owned(), ""),
        ("python3 missing/../../scratch/x.py".to_owned(), ""),
        ("python3 tool.py --opt=../scratch/x.py".to_owned(), ""),
        ("python3 dir-link/x.py".to_owned(), ""),
        ("python3 file-link".to_owned(), ""),
        ("python3 second-link".to_owned(), ""),
        ("python3 dangling".to_owned(), ""),
        ("python3 through".to_owned(), ""),
        ("python3 --opt=file-link".to_owned(), ""),
        ("../scratch/run".to_owned(), ""),
        ("dir-link/run".to_owned(), ""),
        ("python3 x.py".to_owned(), &scratch),
        ("ls".to_owned(), &scratch),
        ("python3 $HN_CODE_SCRATCH/x.py".to_owned(), ""),
    ] {
        assert!(world.asks(&command, cwd).await, "{command} in {cwd:?}");
    }
    for (command, cwd) in [
        ("python3 tool.py", ""),
        ("python3 tool.py", "sub"),
        ("python3 ../tool.py", "sub"),
        ("python3 tool.py --opt=sub/tool.py --empty=", ""),
        ("python3 /usr/lib/x.py", ""),
        ("cargo test scratch", ""),
    ] {
        assert!(!world.asks(command, cwd).await, "{command} in {cwd:?}");
    }
}

#[tokio::test]
async fn a_command_runs_in_scratch_and_every_one_knows_the_folder() {
    let world = World::new();
    let scratch = world.scratch.display().to_string();
    fs::create_dir(world.scratch.join("below")).expect("folder");
    let below = format!("{scratch}/below");
    let alias = world.fixture.root().with_file_name("alias");
    symlink(&world.scratch, &alias);
    let real = fs::canonicalize(&world.scratch).expect("real");
    for (cwd, want) in [
        (scratch.clone(), real.clone()),
        (format!("{scratch}/./"), real.clone()),
        (below, real.join("below")),
        (format!("{}/below", alias.display()), real.join("below")),
    ] {
        let args = world.prepare("pwd -P", &cwd).await;
        assert!(args.as_str().contains(r#""uses_scratch":true"#), "{cwd}");
        let ran = world.fixture.run("run_command", args.as_str()).await;
        assert_eq!(ran.status(), &ToolStatus::Ok, "{}", ran.summary());
        assert_eq!(ran.output_preview(), format!("{}\n", want.display()));
    }
    let told = r#"{"command":"echo $HN_CODE_SCRATCH"}"#;
    let ran = world.fixture.call("run_command", told).await;
    assert_eq!(ran.output_preview(), format!("{scratch}\n"));
}

#[tokio::test]
async fn a_bad_scratch_cwd_is_refused() {
    let world = World::new();
    let scratch = world.scratch.display();
    symlink(&world.fixture.outside(), &world.scratch.join("out"));
    for (cwd, reason) in [
        (format!("{scratch}/missing"), "does not exist"),
        (format!("{scratch}/x.py"), "not a directory"),
        (format!("{scratch}/out"), "outside the scratch folder"),
        (format!("{scratch}/../outside"), "outside the project"),
        (format!("{scratch}2"), "outside the project"),
        ("../scratch".to_owned(), "leaves the workspace"),
    ] {
        let args = json!({ "command": "ls", "cwd": cwd }).to_string();
        let refused = world.fixture.prepare("run_command", &args).await;
        let text = refused.expect_err(&cwd);
        assert!(text.starts_with("cwd: ") && text.contains(reason), "{text}");
    }
}

#[tokio::test]
async fn the_folder_exists_before_the_first_command_needs_it() {
    let fixture = Fixture::with_scratch();
    let scratch = fixture.scratch.clone().expect("scratch");
    let args = r#"{"command":"echo x > $HN_CODE_SCRATCH/made"}"#;
    let ran = fixture.call("run_command", args).await;
    assert_eq!(ran.status(), &ToolStatus::Ok, "{}", ran.summary());
    assert!(scratch.join("made").exists());
    let mode = fs::metadata(&scratch)
        .expect("metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
}
