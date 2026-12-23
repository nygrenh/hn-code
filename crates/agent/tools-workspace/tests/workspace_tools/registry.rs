//! Registry dispatch, descriptors, schemas and policy subjects.
use std::time::Duration;

use agent::{Effect, EffectSet, OutputKind, PolicySubject, ToolArgs, ToolRegistry};
use hn_code_tools_workspace::WorkspaceTools;
use json_base::serde_json::{self, Value};

fn registry() -> WorkspaceTools {
    WorkspaceTools::try_new().expect("registry")
}

fn args(json: &str) -> ToolArgs {
    ToolArgs::try_new(json).expect("args")
}

#[test]
fn registry_lists_the_tools_with_their_effects_and_outputs() {
    let registry = registry();
    let table: Vec<(&str, EffectSet, OutputKind)> = registry
        .descriptors()
        .iter()
        .map(|d| (d.name().as_str(), d.effects(), d.output()))
        .collect();
    let read = EffectSet::from(Effect::ReadWorkspace);
    let write = EffectSet::from(Effect::WriteWorkspace);
    let process = EffectSet::from_iter([Effect::RunProcess, Effect::WriteWorkspace]);
    assert_eq!(
        table,
        [
            ("read_file", read, OutputKind::Text),
            ("search", read, OutputKind::Text),
            ("find_files", read, OutputKind::Text),
            ("edit", write, OutputKind::Diff),
            ("write", write, OutputKind::Diff),
            ("run_command", process, OutputKind::Process),
        ]
    );
}

#[test]
fn registry_dispatch_finds_only_registered_names() {
    let registry = registry();
    for descriptor in registry.descriptors() {
        let tool = registry
            .get(descriptor.name().as_str())
            .expect("registered");
        assert_eq!(tool.descriptor(), descriptor);
    }
    assert!(registry.get("shell").is_none());
    assert!(registry.get("READ_FILE").is_none());
    assert!(registry.get("").is_none());
}

#[test]
fn every_schema_is_a_closed_json_object() {
    for descriptor in registry().descriptors() {
        let schema: Value = serde_json::from_str(descriptor.input_schema()).expect("schema json");
        assert_eq!(schema["type"], "object", "{}", descriptor.name());
        assert_eq!(
            schema["additionalProperties"],
            false,
            "{}",
            descriptor.name()
        );
        assert!(schema["required"].is_array(), "{}", descriptor.name());
    }
}

#[test]
fn run_command_deadline_defaults_to_two_minutes_and_clamps_to_thirty() {
    let registry = registry();
    let tool = registry.get("run_command").expect("run_command");
    let deadlines = tool.descriptor().deadlines();
    assert_eq!(deadlines.default_deadline(), Duration::from_secs(120));
    assert_eq!(deadlines.max_deadline(), Duration::from_secs(1800));
    let asked = |json| tool.requested_deadline(&args(json));
    assert_eq!(asked(r#"{"command":"ls"}"#), None);
    assert_eq!(
        asked(r#"{"command":"ls","timeout":5}"#),
        Some(Duration::from_secs(5))
    );
    assert_eq!(
        asked(r#"{"command":"ls","timeout":99999}"#),
        Some(Duration::from_secs(1800))
    );
    assert_eq!(asked(r#"{"command":"ls","timeout":0}"#), None);
    assert_eq!(asked("not json"), None);
}

#[test]
fn run_command_subject_is_the_argv_only_for_plain_command_lines() {
    let registry = registry();
    let tool = registry.get("run_command").expect("run_command");
    let subject = |command: &str| {
        let json = format!("{{\"command\":{}}}", Value::String(command.to_owned()));
        tool.policy_subject(&args(&json))
    };
    // cmd.exe lines never yield an argv.
    let plain = ["cargo", "test", "-p", "hn-code-agent"].map(String::from);
    assert_eq!(
        subject("cargo test -p hn-code-agent").argv(),
        (!cfg!(windows)).then_some(plain.as_slice())
    );
    for unsafe_line in [
        "cargo test; rm -rf /",
        "echo $HOME",
        "ls | wc",
        "echo `id`",
        "cat ~/x",
        "FOO=1 cargo test",
        "echo 'a b'",
        "a && b",
        "ls > out",
        "",
    ] {
        assert_eq!(
            subject(unsafe_line),
            PolicySubject::from_opaque_command(unsafe_line),
            "{unsafe_line}"
        );
    }
    assert_eq!(tool.policy_subject(&args("{")), PolicySubject::opaque());
}

#[test]
fn file_tool_subjects_are_normalized_paths_and_opaque_when_invalid() {
    let registry = registry();
    for name in ["read_file", "edit", "write"] {
        let tool = registry.get(name).expect(name);
        let json = match name {
            "edit" => r#"{"path":"./src//lib.rs","old":"a","new":"b"}"#,
            "write" => r#"{"path":"./src//lib.rs","content":""}"#,
            _ => r#"{"path":"./src//lib.rs"}"#,
        };
        assert_eq!(
            tool.policy_subject(&args(json)).paths(),
            ["src/lib.rs"],
            "{name}"
        );
        let escape = json.replace("./src//lib.rs", "../etc/passwd");
        assert_eq!(
            tool.policy_subject(&args(&escape)),
            PolicySubject::opaque(),
            "{name}"
        );
        assert_eq!(
            tool.policy_subject(&args("[]")),
            PolicySubject::opaque(),
            "{name}"
        );
    }
    for name in ["search", "find_files"] {
        let tool = registry.get(name).expect(name);
        assert_eq!(
            tool.policy_subject(&args(r#"{"pattern":"x"}"#)),
            PolicySubject::opaque(),
            "{name}"
        );
    }
}
