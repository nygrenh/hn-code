//! The UI state file: round trips and lenient loading of corrupt input.
use crate::prelude::*;

use crate::layouts::builtin;
use crate::persist::{MAX_STATE_BYTES, UiState, load, parse, render, save};
use crate::settings::{Accent, Settings, ThemeMode};

fn custom() -> UiState {
    let l = builtin().remove(3);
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
    }
}

fn json(v: &serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}

#[test]
fn state_round_trips_through_the_file_format() {
    let s = custom();
    let back = parse(&render(&s).unwrap());
    assert!(back.warnings.is_empty(), "{:?}", back.warnings);
    assert_eq!(back.state, s);
}

#[test]
fn save_then_load_round_trips_and_leaves_no_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("gui-state.json");
    save(&path, &custom()).unwrap();
    let loaded = load(&path);
    assert!(loaded.warnings.is_empty());
    assert_eq!(loaded.state, custom());
    assert!(!path.with_extension("json.tmp").exists());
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
    let loaded = parse(br#"{"settings":{"accent":"Teal"}}"#);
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
fn save_into_an_unwritable_path_reports_local_state() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("file");
    std::fs::write(&blocker, b"x").unwrap();
    let error = save(&blocker.join("gui-state.json"), &UiState::default()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LocalState);
}
