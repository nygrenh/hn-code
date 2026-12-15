//! The UI state file: round trips and lenient loading of corrupt input.
use crate::prelude::*;

use crate::dock::Pane;
use crate::layouts::{builtin, default_layout};
use crate::onboarding::Step;
use crate::persist::{
    ComposerDraft, ComposerOverride, LocalRecoveryId, MAX_STATE_BYTES, RecoveredMessage,
    SetupProgress, UiState, WorkspaceState, load, parse, render, save,
};
use crate::settings::{Accent, Settings, ThemeMode};
use client_state::re_exports::{MasterId, ProfileId, ProjectId, SessionId};
use client_state::view::{Mode, Q, TurnOverrides};

fn custom() -> UiState {
    let l = default_layout();
    UiState {
        layout: l.tree,
        shown: l.shown,
        sidebar: false,
        settings: Settings {
            accent: Accent::Rose,
            theme: ThemeMode::Light,
            ui_font: 15.0,
            ..Settings::default()
        },
        layouts: builtin(),
        workspace: WorkspaceState::default(),
    }
}

fn master(byte: u8) -> MasterId {
    MasterId::from_bytes([byte; 32])
}

fn session(master: MasterId, byte: u8) -> Q<SessionId> {
    Q::new(master, SessionId::from_bytes([byte; 16]))
}

fn project(master: MasterId, byte: u8) -> Q<ProjectId> {
    Q::new(master, ProjectId::from_bytes([byte; 16]))
}

fn json(v: &serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}

#[test]
fn state_round_trips_through_the_file_format() {
    let mut s = custom();
    let first = master(1);
    let second = master(2);
    s.workspace = WorkspaceState {
        active_session: Some(session(first, 3)),
        collapsed_projects: vec![project(first, 4), project(second, 4)],
        active_pane: Some(Pane::Queue),
        composer_drafts: vec![ComposerDraft {
            session: session(first, 5),
            text: "hello\nλ world  \n".into(),
        }],
        composer_overrides: vec![ComposerOverride {
            session: session(first, 6),
            overrides: TurnOverrides {
                profile: Some(ProfileId::from_bytes([7; 16])),
                mode: Some(Mode::Plan),
            },
        }],
        recovered_messages: vec![RecoveredMessage {
            id: LocalRecoveryId::new(1).unwrap(),
            session: session(second, 5),
            text: "failed send 🌱\n  ".into(),
        }],
        next_recovery_id: Some(LocalRecoveryId::new(2).unwrap()),
        selected_setup_master: Some(second),
        setup: vec![SetupProgress {
            master: second,
            skipped: vec![Step::Model, Step::Project],
            completed: true,
        }],
        checklist_dismissed: true,
    };
    let back = parse(&render(&s).unwrap());
    assert!(back.warnings.is_empty(), "{:?}", back.warnings);
    assert_eq!(back.state, s);
}

#[test]
fn version_mismatch_discards_the_whole_state_without_migration() {
    let mut value =
        serde_json::from_slice::<serde_json::Value>(&render(&custom()).unwrap()).unwrap();
    value["version"] = serde_json::json!(2);
    let loaded = parse(&json(&value));
    assert_eq!(loaded.state, UiState::default());
    assert!(matches!(
        loaded.warnings.as_slice(),
        [crate::persist::StateWarning::Version]
    ));
}

#[test]
fn workspace_debug_redacts_composer_and_recovery_text() {
    let mut state = custom();
    state.workspace.composer_drafts.push(ComposerDraft {
        session: session(master(1), 2),
        text: "private composer words".into(),
    });
    state.workspace.recovered_messages.push(RecoveredMessage {
        id: LocalRecoveryId::new(1).unwrap(),
        session: session(master(1), 3),
        text: "private recovered words".into(),
    });
    let debug = format!("{state:?}");
    assert!(!debug.contains("private composer words"));
    assert!(!debug.contains("private recovered words"));
    assert!(debug.contains("composer_draft_count: 1"));
    assert!(debug.contains("recovered_message_count: 1"));
}

#[test]
fn local_recovery_ids_are_unique_and_exhaustion_is_typed() {
    let mut workspace = WorkspaceState::default();
    let first = workspace.allocate_recovery_id().unwrap();
    assert_eq!(first.get(), 1);
    workspace.recovered_messages.push(RecoveredMessage {
        id: first,
        session: session(master(1), 2),
        text: "copy".into(),
    });
    assert_eq!(workspace.allocate_recovery_id().unwrap().get(), 2);

    workspace.next_recovery_id = Some(LocalRecoveryId::new(u64::MAX).unwrap());
    let last = workspace.allocate_recovery_id().unwrap();
    assert_eq!(last.get(), u64::MAX);
    assert!(workspace.next_recovery_id.is_none());
    assert_eq!(
        workspace.allocate_recovery_id().unwrap_err().kind(),
        ErrorKind::LocalState
    );

    workspace.next_recovery_id = Some(LocalRecoveryId::new(1).unwrap());
    assert_eq!(
        workspace.allocate_recovery_id().unwrap_err().kind(),
        ErrorKind::LocalState
    );

    workspace.next_recovery_id = Some(LocalRecoveryId::new(1).unwrap());
    workspace.recovered_messages = vec![RecoveredMessage {
        id: LocalRecoveryId::new(4).unwrap(),
        session: session(master(1), 3),
        text: "later id".into(),
    }];
    assert_eq!(
        workspace.allocate_recovery_id().unwrap_err().kind(),
        ErrorKind::LocalState
    );
}

#[test]
fn save_then_load_round_trips_and_leaves_no_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("gui-state.json");
    save(&path, &custom()).unwrap();
    let loaded = load(&path);
    assert!(loaded.warnings.is_empty());
    assert_eq!(loaded.state, custom());
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        1
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn missing_file_loads_defaults_silently() {
    let dir = tempfile::tempdir().unwrap();
    let loaded = load(&dir.path().join("absent.json"));
    assert!(loaded.warnings.is_empty());
    assert_eq!(loaded.state, UiState::default());
}

#[test]
fn corrupt_file_loads_defaults_with_a_warning() {
    for bytes in [&b"{not json"[..], b"[1,2,3]", b"\xff\xfe", b""] {
        let loaded = parse(bytes);
        assert_eq!(loaded.state, UiState::default());
        assert_eq!(loaded.warnings.len(), 1, "{bytes:?}");
    }
}

#[test]
fn corrupt_file_on_disk_never_panics() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gui-state.json");
    std::fs::write(&path, b"\x00\x01garbage").unwrap();
    let loaded = load(&path);
    assert_eq!(loaded.state, UiState::default());
    assert!(!loaded.warnings.is_empty());
}

#[test]
fn oversized_file_is_rejected_with_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gui-state.json");
    let size = usize::try_from(MAX_STATE_BYTES).unwrap() + 1;
    std::fs::write(&path, vec![b' '; size]).unwrap();
    let loaded = load(&path);
    assert_eq!(loaded.state, UiState::default());
    assert!(
        loaded.warnings[0]
            .wording()
            .detail
            .is_some_and(|detail| detail.contains("too large"))
    );
}

#[test]
fn parse_rejects_oversized_input_before_json_decoding() {
    let bytes = vec![b' '; usize::try_from(MAX_STATE_BYTES).unwrap() + 1];
    let loaded = parse(&bytes);
    assert_eq!(loaded.state, UiState::default());
    assert!(matches!(
        loaded.warnings.as_slice(),
        [crate::persist::StateWarning::TooLarge]
    ));
}

#[test]
fn oversized_save_preserves_the_previous_file_and_writes_no_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gui-state.json");
    let previous = b"previous state";
    std::fs::write(&path, previous).unwrap();
    let mut state = UiState::default();
    state.workspace.composer_drafts.push(ComposerDraft {
        session: session(master(1), 2),
        text: "x".repeat(usize::try_from(MAX_STATE_BYTES).unwrap() + 1),
    });
    let error = save(&path, &state).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LocalState);
    assert_eq!(std::fs::read(&path).unwrap(), previous);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn aggregate_draft_overflow_is_rejected_before_temp_creation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gui-state.json");
    std::fs::write(&path, b"prior").unwrap();
    let mut state = UiState::default();
    state.workspace.composer_drafts = vec![
        ComposerDraft {
            session: session(master(1), 1),
            text: "a".repeat(600_000),
        },
        ComposerDraft {
            session: session(master(1), 2),
            text: "b".repeat(600_000),
        },
    ];
    assert_eq!(
        save(&path, &state).unwrap_err().kind(),
        ErrorKind::LocalState
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"prior");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn escaped_text_that_expands_past_the_file_limit_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gui-state.json");
    std::fs::write(&path, b"prior").unwrap();
    let mut state = UiState::default();
    state.workspace.composer_drafts.push(ComposerDraft {
        session: session(master(1), 1),
        text: "\0".repeat(180_000),
    });
    assert_eq!(
        save(&path, &state).unwrap_err().kind(),
        ErrorKind::LocalState
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"prior");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn replacing_a_symlink_replaces_the_link_without_truncating_its_target() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gui-state.json");
    let target = dir.path().join("outside.json");
    std::fs::write(&target, b"outside remains").unwrap();
    symlink(&target, &path).unwrap();
    save(&path, &UiState::default()).unwrap();
    assert!(
        !std::fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"outside remains");
}

#[test]
fn failed_replace_keeps_the_existing_path_and_cleans_the_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gui-state.json");
    std::fs::create_dir(&path).unwrap();
    let error = save(&path, &UiState::default()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LocalState);
    assert!(path.is_dir());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn bad_fields_fall_back_one_by_one() {
    let good = serde_json::from_slice::<serde_json::Value>(&render(&custom()).unwrap()).unwrap();
    // A broken layout keeps the other fields.
    let mut v = good.clone();
    v["layout"] = serde_json::json!({"Leaf": 0});
    let loaded = parse(&json(&v));
    assert_eq!(loaded.state.layout, UiState::default().layout);
    assert_eq!(loaded.state.settings, custom().settings);
    assert_eq!(loaded.warnings.len(), 1);
    // An unknown accent resets settings only.
    let mut v = good.clone();
    v["settings"]["accent"] = serde_json::json!("Plaid");
    let loaded = parse(&json(&v));
    assert_eq!(loaded.state.settings, Settings::default());
    assert_eq!(loaded.state.layout, custom().layout);
    // A non-bool sidebar flag.
    let mut v = good;
    v["sidebar"] = serde_json::json!("yes");
    assert!(parse(&json(&v)).state.sidebar);
}

#[test]
fn wrong_visibility_length_or_nothing_shown_is_rejected() {
    let mut v = serde_json::from_slice::<serde_json::Value>(&render(&custom()).unwrap()).unwrap();
    v["shown"] = serde_json::json!([true, true, false]);
    let loaded = parse(&json(&v));
    assert_eq!(loaded.state.shown, UiState::default().shown);
    v["shown"] = serde_json::json!([false, false, false, false, false, false]);
    assert_eq!(parse(&json(&v)).state.shown, UiState::default().shown);
}

#[test]
fn unknown_pane_index_is_rejected() {
    let mut v = serde_json::from_slice::<serde_json::Value>(&render(&custom()).unwrap()).unwrap();
    v["layout"] = serde_json::json!({"Split": {"id": 1, "axis": "Row", "ratio": 0.5, "a": {"Leaf": 0}, "b": {"Leaf": 99}}});
    let loaded = parse(&json(&v));
    assert_eq!(loaded.state.layout, UiState::default().layout);
    assert_eq!(loaded.warnings.len(), 1);
}

#[test]
fn malformed_saved_layouts_are_dropped_individually() {
    let mut v = serde_json::from_slice::<serde_json::Value>(&render(&custom()).unwrap()).unwrap();
    let keep = v["layouts"][0].clone();
    v["layouts"] =
        serde_json::json!([keep, {"junk": 1}, {"name": "", "tree": {"Leaf": 0}, "shown": [true]}]);
    let loaded = parse(&json(&v));
    assert_eq!(loaded.state.layouts.len(), 1);
    assert_eq!(loaded.state.layouts[0].name, builtin()[0].name);
    assert_eq!(loaded.warnings.len(), 1);
}

#[test]
fn missing_settings_fields_take_defaults() {
    let mut value =
        serde_json::from_slice::<serde_json::Value>(&render(&UiState::default()).unwrap()).unwrap();
    value["settings"] = serde_json::json!({"accent":"Teal"});
    let loaded = parse(&json(&value));
    assert_eq!(
        loaded.state.settings,
        Settings {
            accent: Accent::Teal,
            ..Settings::default()
        }
    );
    assert!(loaded.warnings.is_empty());
}

#[test]
fn malformed_workspace_is_discarded_with_a_typed_warning() {
    let mut value =
        serde_json::from_slice::<serde_json::Value>(&render(&custom()).unwrap()).unwrap();
    value["workspace"]["active_pane"] = serde_json::json!(99);
    let loaded = parse(&json(&value));
    assert_eq!(loaded.state.workspace, WorkspaceState::default());
    assert!(matches!(
        loaded.warnings.as_slice(),
        [crate::persist::StateWarning::Workspace]
    ));
}

#[test]
fn duplicate_workspace_recovery_ids_are_rejected() {
    let mut value =
        serde_json::from_slice::<serde_json::Value>(&render(&UiState::default()).unwrap()).unwrap();
    let master = master(1).to_string();
    let session_id = SessionId::from_bytes([2; 16]).to_string();
    value["workspace"]["recovered_messages"] = serde_json::json!([
        {"id": 1, "session": {"master": master, "session": session_id}, "text": "first"},
        {"id": 1, "session": {"master": master, "session": session_id}, "text": "second"}
    ]);
    value["workspace"]["next_recovery_id"] = serde_json::json!(2);
    let loaded = parse(&json(&value));
    assert_eq!(loaded.state.workspace, WorkspaceState::default());
    assert!(matches!(
        loaded.warnings.as_slice(),
        [crate::persist::StateWarning::Workspace]
    ));
}

#[test]
fn duplicate_composer_overrides_are_rejected() {
    let mut value =
        serde_json::from_slice::<serde_json::Value>(&render(&UiState::default()).unwrap()).unwrap();
    let kept = serde_json::json!({
        "session": {"master": master(1).to_string(), "session": SessionId::from_bytes([2; 16]).to_string()},
        "profile": null,
        "mode": "Plan"
    });
    value["workspace"]["composer_overrides"] = serde_json::json!([kept, kept]);
    let loaded = parse(&json(&value));
    assert_eq!(loaded.state.workspace, WorkspaceState::default());
    assert!(matches!(
        loaded.warnings.as_slice(),
        [crate::persist::StateWarning::Workspace]
    ));
}

#[test]
fn save_into_an_unwritable_path_reports_local_state() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("file");
    std::fs::write(&blocker, b"x").unwrap();
    let error = save(&blocker.join("gui-state.json"), &UiState::default()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LocalState);
}
