//! Ordering at the GUI update boundary and the blocking writer.
use crate::prelude::*;

use std::time::Duration;

use crate::app::App;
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

#[tokio::test]
async fn blocking_writer_saves_the_checkpoint_and_reports_a_path_failure() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gui-state.json");
    let obstruction = dir.path().join("directory-as-file");
    std::fs::create_dir(&obstruction).unwrap();
    let mut state = UiState::default();
    state.settings.toasts = false;
    tokio::time::timeout(
        Duration::from_secs(3),
        write_ui_state(file.clone(), state.clone()),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!persist::load(&file).state.settings.toasts);
    let error = tokio::time::timeout(Duration::from_secs(3), write_ui_state(obstruction, state))
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LocalState);
}
