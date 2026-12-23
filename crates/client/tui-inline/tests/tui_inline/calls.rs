//! The calls panel in the live region.

use hn_code_tui_inline::CallsPanel;

use crate::common::terminal;
use crate::vt::Vt;

fn panel() -> CallsPanel {
    let rows = (1..=6).map(|n| format!("{n}. Read file_{n}.rs")).collect();
    CallsPanel::new("script calls · Clean up")
        .with_rows(rows)
        .with_note("calls 1–6 of 6")
}

#[test]
fn the_panel_draws_above_the_status_line_and_leaves_no_trace() {
    let vt = Vt::new(24, 80);
    let mut ui = terminal(&vt);
    ui.live_mut().set_status(Some("idle".to_owned()));
    ui.set_calls(Some(panel()));
    ui.draw(None).unwrap();
    let screen = vt.screen();
    let at = |text: &str| screen.iter().position(|row| row.contains(text));
    assert!(at("Clean up") < at("file_1.rs") && at("file_6.rs") < at("calls 1–6 of 6"));
    assert!(
        at("Esc done").is_some() && at("Esc done") < at("idle"),
        "{screen:#?}"
    );
    ui.set_calls(None);
    ui.draw(None).unwrap();
    let screen = vt.screen();
    assert!(
        !screen.iter().any(|row| row.contains("file_")),
        "{screen:#?}"
    );
}

#[test]
fn a_short_terminal_drops_calls_before_the_keys() {
    let rows = panel().layout(80, 4);
    let rows: Vec<_> = rows.iter().map(|row| row.text().trim_end()).collect();
    assert_eq!(rows.len(), 4);
    assert!(
        rows[1].contains("file_1.rs") && rows[3].contains("Esc done"),
        "{rows:#?}"
    );
    assert!(panel().layout(80, 0).is_empty());
}
