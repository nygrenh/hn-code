//! Catalog actions without a display: grouping, session management, search,
//! runtime-provided pickers and branch actions, against a recording sink.
use crate::prelude::*;

use std::sync::{Arc, Mutex, PoisonError};

use client_state::re_exports::{MasterId, ProjectId, SessionId};
use client_state::view::{
    ClientEvent, Intent, IntentId, IntentReply, IntentStatus, MasterPhase, Q, SessionRow,
};

use iced::widget::text_editor;

use crate::app::{App, Message};
use crate::live::IntentSink;
use crate::model::{MasterRow, Model};
use crate::persist::UiState;
use crate::projects::CatalogMsg;

mod actions;
mod branch;
mod efforts;
mod environments;
mod grouping;
pub(super) mod model_servers;
mod models;
mod offers;
mod openrouter;
mod profile_edit;
mod profiles;
mod projects;
mod rekey;
mod sessions;
mod setup;
mod unarchive;
mod wizards;

/// Records intents with ids that never repeat.
#[derive(Debug, Default)]
struct Recorder {
    sent: Mutex<Vec<(IntentId, Intent)>>,
    next: Mutex<u64>,
}

impl IntentSink for Recorder {
    fn submit(&self, intent: Intent) -> Result<IntentId, Error> {
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        *next = next.saturating_add(1);
        let id = IntentId::new(*next);
        self.sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((id, intent));
        Ok(id)
    }
}

impl Recorder {
    /// Everything sent since the last take.
    fn take_all(&self) -> Vec<(IntentId, Intent)> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }

    /// What was sent, without the background reads of the open session's rules.
    fn take(&self) -> Vec<(IntentId, Intent)> {
        let mut sent = self.take_all();
        sent.retain(|(_, intent)| {
            !matches!(
                intent,
                Intent::Read(client_state::view::ReadRequest::GetSession(_))
            )
        });
        sent
    }

    fn intents(&self) -> Vec<Intent> {
        self.take().into_iter().map(|(_, intent)| intent).collect()
    }
}

/// A live shell over `model` after its first snapshot, and what that sent.
fn first_snapshot(model: Model) -> (App, Arc<Recorder>, Vec<(IntentId, Intent)>) {
    let recorder = Arc::new(Recorder::default());
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    app.sink = Some(Arc::clone(&recorder) as Arc<dyn IntentSink>);
    drop(app.update(Message::Snapshot(Arc::new(model))));
    let sent = recorder.take();
    (app, recorder, sent)
}

/// A live shell over `model` after its first snapshot, intents cleared.
fn app_with(model: Model) -> (App, Arc<Recorder>) {
    let (app, recorder, _) = first_snapshot(model);
    (app, recorder)
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        let insert = text_editor::Action::Edit(text_editor::Edit::Insert(c));
        drop(app.update(Message::Edit(insert)));
    }
}

/// The demo content, live.
fn demo() -> (App, Arc<Recorder>) {
    app_with(crate::demo::model().unwrap())
}

fn cat(app: &mut App, m: CatalogMsg) {
    drop(app.update(Message::Catalog(m)));
}

fn reply(app: &mut App, id: IntentId, reply: IntentReply) {
    let status = IntentStatus::Completed(reply);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
}

fn read_reply(
    app: &mut App,
    query: client_state::view::ReadRequest,
    result: Result<IntentReply, client_state::view::IntentFailure>,
) {
    let mut model = (*app.model).clone();
    model.set_read(query, result);
    drop(app.update(Message::Snapshot(Arc::new(model))));
}

fn seed_offers(app: &mut App, master: MasterId) {
    use client_state::view::{MasterInfoView, ReadRequest};
    let offers = app.catalog.offers.get(&master).cloned().unwrap_or_default();
    let model = Arc::make_mut(&mut app.model);
    model.set_read(
        ReadRequest::ListProfiles(master),
        Ok(IntentReply::Profiles {
            profiles: offers.profiles,
            title_profile: None,
            servers: offers.servers,
        }),
    );
    model.set_read(
        ReadRequest::GetMasterInfo(master),
        Ok(IntentReply::MasterInfo(Box::new(MasterInfoView {
            id: master,
            name: "fixture".into(),
            provider_kinds: offers.provider_kinds,
            modes: offers.modes,
            tools: vec![],
        }))),
    );
}

fn action_status(app: &mut App, (id, intent): &(IntentId, Intent), status: IntentStatus) {
    use client_state::view::{IntentAction, Target};
    let Intent::Mutate(mutation) = intent else {
        panic!("expected a mutation")
    };
    let action = Some(Arc::new(IntentAction {
        target: Target::of(mutation),
        kind: mutation.kind(),
    }));
    drop(app.update(Message::Client(ClientEvent::Intent {
        id: *id,
        status,
        action,
    })));
}

/// The demo plus a second master `other` with one project and one session.
fn two_masters() -> (Model, MasterId) {
    let mut model = crate::demo::model().unwrap();
    let other = MasterId::from_bytes([9; 32]);
    let mut project = model.list.projects[0].clone();
    project.id = Q::new(other, ProjectId::from_bytes([0x51; 16]));
    project.name = "server".into();
    let mut session = model.list.sessions[0].clone();
    session.id = Q::new(other, SessionId::from_bytes([0x52; 16]));
    session.project = *project.id.id();
    session.title = "Deploy the master".into();
    model.list.projects.push(project);
    model.list.sessions.push(session);
    model.masters.push(MasterRow {
        id: other,
        label: "server".into(),
        phase: MasterPhase::Ready,
        cached: false,
        max_blob_chunk: None,
    });
    (model, other)
}

/// A copy of `row` under another id and title.
fn renamed(row: &SessionRow, tag: u8, title: &str) -> SessionRow {
    let mut copy = row.clone();
    copy.id = Q::new(row.id.master(), SessionId::from_bytes([tag; 16]));
    copy.title = title.into();
    copy
}
