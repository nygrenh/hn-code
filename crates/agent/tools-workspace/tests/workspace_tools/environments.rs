//! run_command in the environment its call was admitted with.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use agent::{
    FieldValue, OperationEnd, Tool, ToolArgs, ToolOutcome,
    re_exports::{CommandEnvironment, EnvironmentIdentity},
};
use exec::{Environment, KeptEnvironment, SourceIdentity};
use hn_code_tools_workspace::RunCommandTool;
use runtime_base::CancellationToken;

use crate::fixtures::{Fixture, error_message};

#[derive(Debug)]
struct Kept;

impl KeptEnvironment for Kept {
    fn identity(&self) -> EnvironmentIdentity {
        EnvironmentIdentity::from_bytes([7; 32])
    }
    fn source(&self) -> SourceIdentity {
        SourceIdentity::from_bytes([7; 32])
    }
    fn commit(&self) -> &str {
        "commit"
    }
    fn system(&self) -> &str {
        "system"
    }
    fn variables(&self) -> Vec<String> {
        vec!["PATH".to_owned()]
    }
    fn environment(&self) -> Result<Environment, exec::Error> {
        Environment::standard()
            .set("PATH", "/nowhere")?
            .set("CC", "captured-cc")
    }
}

async fn run(fixture: &Fixture, environment: CommandEnvironment, command: &str) -> ToolOutcome {
    let tool = RunCommandTool::try_new().expect("tool");
    let context = fixture
        .context(CancellationToken::new(), Duration::from_secs(60))
        .with_environment(environment);
    let args = format!(r#"{{"command":"{command}"}}"#);
    let args = ToolArgs::try_new(args).expect("args");
    tool.invoke(context, args).await.expect("outcome")
}

fn captured(active: &Arc<AtomicBool>) -> CommandEnvironment {
    let active = Arc::clone(active);
    let check = Arc::new(move || active.load(Ordering::SeqCst));
    CommandEnvironment::captured(Arc::new(Kept), check).expect("usable")
}

#[tokio::test]
async fn a_command_gets_the_captured_variables_and_a_missing_program_is_explained() {
    let fixture = Fixture::new();
    let active = Arc::new(AtomicBool::new(true));
    let outcome = run(&fixture, captured(&active), "echo $CC $PATH").await;
    assert_eq!(outcome.output_preview(), "captured-cc /nowhere\n");
    let outcome = run(&fixture, captured(&active), "git status").await;
    assert_eq!(outcome.exit_code(), Some(127));
    let summary = outcome.summary();
    assert!(summary.contains("captured Nix dev shell"), "{summary}");
    assert!(summary.contains("git"), "{summary}");
    let hint = outcome.result().expect("result").field("hint");
    assert!(matches!(hint, Some(FieldValue::Text(text)) if text.contains("flake.nix")));

    let missing = "definitely-no-such-program";
    let outcome = run(&fixture, CommandEnvironment::default(), missing).await;
    assert_eq!(outcome.exit_code(), Some(127));
    assert_eq!(outcome.summary(), "command exited with code 127");
}

#[tokio::test]
async fn a_change_between_the_start_and_the_launch_runs_nothing() {
    let fixture = Fixture::new();
    let active = Arc::new(AtomicBool::new(false));
    let outcome = run(&fixture, captured(&active), "echo x > ran").await;
    assert!(error_message(&outcome).contains("nothing ran"));
    assert_eq!(outcome.exit_code(), None);
    assert!(!fixture.root().join("ran").exists());
    // A failed operation would count as a process that may still run.
    assert_eq!(fixture.operations.ended(OperationEnd::Completed), 1);
}
