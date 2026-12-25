//! Live wiring without a display: fake snapshots and client events drive `update`,
//! and a recording sink stands in for the runtime.
use crate::prelude::*;

use std::sync::{Arc, Mutex, PoisonError};

use client_state::re_exports::{ApprovalId, SessionId};
use client_state::view::{Intent, IntentId, Q};
use iced::widget::text_editor;

use crate::app::{App, Message};
use crate::live::IntentSink;
use crate::model::Model;
use crate::persist::UiState;

mod approvals;
mod attention;
mod choices;
pub(super) mod delivery;
mod files;
mod intents;
mod keys;
mod model;
mod notify;
mod plans;
pub(super) mod queue;
mod status;
mod summaries;

/// Records intents with ids that never repeat; fails every submit when `fail` is set.
#[derive(Debug, Default)]
pub(in crate::tests) struct Recorder {
    intents: Mutex<Vec<(IntentId, Intent)>>,
    next: Mutex<u64>,
    fail: bool,
}

impl IntentSink for Recorder {
    fn submit(&self, intent: Intent) -> Result<IntentId, Error> {
        if self.fail {
            return Err(gui_err!(Runtime, "too many commands are waiting"));
        }
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        *next = next.saturating_add(1);
        let id = IntentId::new(*next);
        let mut intents = self.intents.lock().unwrap_or_else(PoisonError::into_inner);
        intents.push((id, intent));
        Ok(id)
    }
}

impl Recorder {
    fn take(&self) -> Vec<Intent> {
        self.take_ids()
            .into_iter()
            .map(|(_, intent)| intent)
            .collect()
    }

    /// Everything sent since the last take.
    fn take_all_ids(&self) -> Vec<(IntentId, Intent)> {
        std::mem::take(&mut *self.intents.lock().unwrap())
    }

    /// What was sent, without the background reads of the open session's rules.
    pub(in crate::tests) fn take_ids(&self) -> Vec<(IntentId, Intent)> {
        let mut sent = self.take_all_ids();
        sent.retain(|(_, intent)| {
            !matches!(
                intent,
                Intent::Read(client_state::view::ReadRequest::GetSession(_))
            )
        });
        sent
    }
}

/// An empty shell whose intents go to the returned recorder.
fn live_app(fail: bool) -> (App, Arc<Recorder>) {
    let recorder = Arc::new(Recorder {
        fail,
        ..Recorder::default()
    });
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    app.sink = Some(Arc::clone(&recorder) as Arc<dyn IntentSink>);
    (app, recorder)
}

/// The demo snapshots as a runtime snapshot.
fn snapshot() -> Arc<Model> {
    Arc::new(crate::demo::model().unwrap())
}

/// A live shell after the first snapshot, with that snapshot's intents cleared.
pub(in crate::tests) fn connected() -> (App, Arc<Recorder>) {
    let (mut app, recorder) = live_app(false);
    app.setup.finished = true;
    drop(app.update(Message::Snapshot(snapshot())));
    crate::demo::show_sample(&mut app);
    recorder.take();
    (app, recorder)
}

/// The demo's pending approval.
fn pending_approval(app: &App) -> (Q<SessionId>, ApprovalId) {
    let session = app.model.newest().unwrap();
    let view = app.model.transcript(session).unwrap();
    let (_, _, approval) = view.pending_approvals().next().unwrap();
    (session, approval.id)
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        drop(app.update(Message::Edit(text_editor::Action::Edit(
            text_editor::Edit::Insert(c),
        ))));
    }
}
