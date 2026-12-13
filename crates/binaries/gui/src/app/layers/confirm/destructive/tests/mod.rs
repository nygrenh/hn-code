use crate::prelude::*;

use crate::app::{App, ConfirmMsg, Message};
use crate::persist::{RecoveredMessage, UiState};

#[test]
fn confirmation_discards_only_its_local_recovery_copy() {
    let model = crate::demo::model().unwrap();
    let session = model.newest().unwrap();
    let mut state = UiState::default();
    let first = state.workspace.allocate_recovery_id().unwrap();
    let second = state.workspace.allocate_recovery_id().unwrap();
    for id in [first, second] {
        state.workspace.recovered_messages.push(RecoveredMessage {
            id,
            session,
            text: "Two identical failed sends\n ".into(),
        });
    }
    let mut app = App::new(model, state, true, None);
    drop(app.update(Message::DiscardRecovered(first)));
    let owner = app.layers.focus_key().unwrap();
    assert!(app.recovered_message(first).is_some());
    drop(app.update(Message::Confirm(ConfirmMsg::Apply(owner))));
    assert!(app.recovered_message(first).is_none());
    assert!(app.recovered_message(second).is_some());

    drop(app.update(Message::DiscardRecovered(second)));
    drop(app.update(Message::Confirm(ConfirmMsg::Apply(owner))));
    assert!(app.recovered_message(second).is_some());
}
