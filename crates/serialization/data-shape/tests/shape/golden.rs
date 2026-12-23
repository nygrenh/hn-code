//! Exact descriptions of realistic inputs in both modes.
//!
//! `HN_CODE_UPDATE_SNAPSHOTS=1` rewrites the expected files.

use crate::{inputs, json_value};
use hn_code_data_shape::{Mode, describe_text};
use serde_json::json;
use std::path::PathBuf;

fn check(name: &str, mode: Mode, actual: &str) {
    let suffix = if mode == Mode::Full {
        "full"
    } else {
        "structure"
    };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/shape/golden")
        .join(format!("{name}.{suffix}.txt"));
    if std::env::var_os("HN_CODE_UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(actual, expected, "{name} in {mode:?} mode");
}

#[test]
fn texts_match_their_goldens() {
    for (name, text) in [
        ("json_lines", inputs::json_lines()),
        ("units", inputs::units()),
        ("csv", inputs::csv()),
        ("test_run", inputs::test_run()),
        ("commit_log", inputs::commit_log()),
        ("hidden_value", inputs::hidden_value()),
        ("environment", inputs::environment()),
        ("nested_json", inputs::nested_json()),
        ("empty", String::new()),
    ] {
        for mode in [Mode::Full, Mode::Structure] {
            let shape = describe_text(&text, mode, &mut || false).unwrap();
            check(name, mode, shape.as_str());
        }
    }
}

#[test]
fn values_match_their_goldens() {
    let result = json!({
        "call_id": "3fa9c1d2",
        "exit_code": 0,
        "output": inputs::json_lines(),
        "signal": null,
    });
    let maps = json!({
        "users": {"mara": {"age": 31, "mail": "m@example.org"}, "timo": {"age": 40, "mail": "t@example.org"}},
        "totals": {"mara": 4, "timo": 5, "ulla": 9},
        "names": ["mara", "timo", null, "ulla k"],
    });
    let texts = json!(["src/a.rs:10", "src/b.rs:7", 4, "src/c.rs"]);
    for (name, value) in [
        ("command_result", result),
        ("maps", maps),
        ("text_list", texts),
    ] {
        for mode in [Mode::Full, Mode::Structure] {
            check(name, mode, &json_value::describe(&value, mode));
        }
    }
}

#[test]
fn backtraces_do_not_hide_test_results() {
    let shape = describe_text(&inputs::test_run(), Mode::Full, &mut || false).unwrap();
    assert!(shape.as_str().contains("40x ok | 1x FAILED"), "{shape}");
    assert!(shape.as_str().contains("panicked"), "{shape}");
}

#[test]
fn odd_values_show_in_columns_with_many_values() {
    let shape = describe_text(&inputs::hidden_value(), Mode::Full, &mut || false).unwrap();
    assert!(shape.as_str().contains("<399x * | 1x #>"), "{shape}");
}
