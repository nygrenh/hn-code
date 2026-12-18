//! Ordering at the GUI update boundary and the blocking writer.
use crate::prelude::*;

use std::time::Duration;

use crate::app::{App, Message};
use crate::persist::{self, UiState};

use super::write_ui_state;

#[test]
fn preference_requests_during_a_write_coalesce_into_one_next_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(
        crate::demo::model().unwrap(),
        UiState::default(),
        true,
        Some(dir.path().join("gui-state.json")),
    );
    drop(app.save());
    assert!(app.writer.writing);
    assert!(!app.writer.pending);
    drop(app.save());
    drop(app.save());
    assert!(app.writer.pending);

    drop(app.ui_state_saved(Ok(())));
    assert!(app.writer.writing);
    assert!(!app.writer.pending);
    drop(app.ui_state_saved(Ok(())));
    assert!(!app.writer.writing);
}

#[test]
fn a_divider_drag_is_saved_once_on_release() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(
        crate::demo::model().unwrap(),
        UiState::default(),
        true,
        Some(dir.path().join("gui-state.json")),
    );
    let &crate::dock::Node::Split { id, .. } = app.workbench.tree() else {
        panic!("the default layout is split");
    };
    let before = app.workbench.tree().clone();
    for ratio in [0.3, 0.35, 0.4] {
        drop(app.update(Message::Resize(id, ratio)));
        assert!(!app.writer.writing);
    }
    drop(app.update(Message::DividerReleased));
    assert!(app.writer.writing);
    assert!(!app.writer.pending);
    assert_ne!(app.capture_ui_state().layout, before);
}

#[test]
fn only_a_changed_saved_value_writes() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(
        crate::demo::model().unwrap(),
        UiState::default(),
        true,
        Some(dir.path().join("gui-state.json")),
    );
    drop(app.update(Message::Noop));
    drop(
        app.update(Message::Edit(iced::widget::text_editor::Action::Edit(
            iced::widget::text_editor::Edit::Insert('a'),
        ))),
    );
    assert!(!app.writer.writing);
    // No message names this change; the next one still saves it.
    app.sidebar = !app.sidebar;
    drop(app.update(Message::Noop));
    assert!(app.writer.writing);
}

#[tokio::test]
async fn blocking_writer_saves_the_checkpoint_and_reports_a_path_failure() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gui-state.json");
    let obstruction = dir.path().join("directory-as-file");
    std::fs::create_dir(&obstruction).unwrap();
    let mut state = UiState::default();
    state.settings.desktop = crate::settings::DesktopPolicy::Off;
    tokio::time::timeout(
        Duration::from_secs(3),
        write_ui_state(file.clone(), state.clone()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        persist::load(&file).state.settings.desktop,
        crate::settings::DesktopPolicy::Off
    );
    let error = tokio::time::timeout(Duration::from_secs(3), write_ui_state(obstruction, state))
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LocalState);
}
