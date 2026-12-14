//! Setup checklist routing and per-master selection.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_runtime::re_exports::{MasterId, MasterState};
use client_state::re_exports::DeviceId;
use client_state::view::{
    DeviceView, Fetch, IntentReply, MasterPhase, ReadRequest, Remote, RemoteSource,
};

use crate::app::{App, Layer, LayerId, Message};
use crate::connection::{ConnMsg, MasterEntry};
use crate::model::Model;
use crate::onboarding::{OnbMsg, Step};
use crate::persist::UiState;

fn master(byte: u8) -> MasterId {
    MasterId::from_bytes([byte; 32])
}

fn entry(id: MasterId, phase: MasterPhase) -> MasterEntry {
    MasterEntry {
        id,
        label: "Home".into(),
        endpoints: vec![],
        auto_connect: true,
        state: MasterState::Active,
        last_ready: None,
        phase,
        device: Some(DeviceView {
            id: DeviceId::from_bytes([3; 32]),
            name: "laptop".into(),
        }),
    }
}

fn app(entries: Vec<MasterEntry>) -> App {
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    app.connection.masters = entries;
    app.onboarding.enabled = true;
    app
}

fn onb(app: &mut App, message: OnbMsg) {
    drop(app.update(Message::Onboarding(message)));
}

fn open(app: &mut App) -> LayerId {
    onb(app, OnbMsg::OpenChecklist);
    app.layers.setup_id().unwrap()
}

fn profiles(app: &mut App, id: MasterId, fetch: Fetch, source: RemoteSource) {
    Arc::make_mut(&mut app.model).reads.insert(
        ReadRequest::ListProfiles(id),
        Remote {
            value: Some(Arc::new(IntentReply::Profiles {
                profiles: vec![],
                title_profile: None,
            })),
            fetch,
            source,
        },
    );
}

#[test]
fn no_master_setup_can_close_and_late_actions_cannot_reopen_or_dismiss_it() {
    let mut app = app(vec![]);
    app.onboarding_sync();
    let first = app.layers.setup_id().unwrap();
    drop(app.view());
    onb(&mut app, OnbMsg::CloseChecklist(first));
    assert!(!app.onboarding_visible());
    let second = open(&mut app);
    assert_ne!(first, second);
    onb(&mut app, OnbMsg::Open(first, Step::Master));
    onb(&mut app, OnbMsg::CloseChecklist(first));
    assert_eq!(app.layers.focus_key(), Some(second));
    drop(app.update(Message::DismissLayer));
    assert!(!app.onboarding_visible());
}

#[test]
fn a_returning_user_does_not_see_setup_during_unconfirmed_startup() {
    let mut app = app(vec![entry(master(1), MasterPhase::Disconnected)]);
    Arc::make_mut(&mut app.model).list.loaded = true;
    profiles(&mut app, master(1), Fetch::Idle, RemoteSource::Cache);
    app.onboarding_sync();
    assert!(!app.onboarding_visible());
    let checklist = open(&mut app);
    drop(app.view());
    assert_eq!(app.layers.focus_key(), Some(checklist));
}

#[test]
fn enabled_steps_open_against_the_explicitly_selected_master() {
    let first = master(1);
    let second = master(2);
    let mut app = app(vec![
        entry(first, MasterPhase::Disconnected),
        entry(second, MasterPhase::Ready),
    ]);
    profiles(&mut app, second, Fetch::Idle, RemoteSource::Live);
    let checklist = open(&mut app);
    assert_eq!(app.layers.focus_key(), Some(checklist));
    onb(&mut app, OnbMsg::Open(checklist, Step::Model));
    assert_eq!(app.layers.focus_key(), Some(checklist));

    onb(&mut app, OnbMsg::Select(checklist, second));
    onb(&mut app, OnbMsg::Open(checklist, Step::Device));
    let device = app.layers.focus_key().unwrap();
    assert_ne!(device, checklist);
    assert_eq!(app.layers.parent_of(device), Some(checklist));
    assert!(matches!(app.layers.top(), Some(Layer::DeviceRename(_))));
    drop(app.update(Message::Connection(ConnMsg::DeviceName(
        crate::connection::NameMsg::Save(device),
    ))));
    assert_eq!(app.layers.focus_key(), Some(checklist));

    onb(&mut app, OnbMsg::Open(checklist, Step::Project));
    let project = app.layers.focus_key().unwrap();
    assert_eq!(app.layers.parent_of(project), Some(checklist));
    drop(app.update(Message::FormCancel(project)));
    assert_eq!(app.layers.focus_key(), Some(checklist));

    onb(&mut app, OnbMsg::Open(checklist, Step::Model));
    assert_eq!(app.layers.profiles().unwrap().master, Some(second));
    assert_eq!(
        app.layers.parent_of(app.layers.focus_key().unwrap()),
        Some(checklist)
    );
    drop(app.update(Message::DismissLayer));
    assert_eq!(app.layers.focus_key(), Some(checklist));
    onb(&mut app, OnbMsg::Open(checklist, Step::Session));
    assert_eq!(app.layers.focus_key(), Some(checklist));
}

#[test]
fn the_palette_offers_setup_and_add_master_outside_appearance() {
    use crate::palette::{Cmd, Section};
    let app = app(vec![entry(master(1), MasterPhase::Ready)]);
    let entries = app.palette_entries();
    for cmd in [Cmd::Setup, Cmd::AddMaster, Cmd::Profiles] {
        let entry = entries.iter().find(|e| e.cmd == cmd).unwrap();
        assert_eq!(entry.section, Section::Setup);
        assert!(!entry.detail.is_empty());
    }
    assert!(matches!(Cmd::Setup.press(), Message::Command(Cmd::Setup)));
}

#[test]
fn setup_does_not_open_after_a_dialog_the_user_opened_first() {
    let mut app = app(vec![]);
    app.layers.set_masters(true);
    app.onboarding_sync();
    app.layers.set_masters(false);
    app.onboarding_sync();
    assert!(!app.onboarding_visible());
}

#[test]
fn setup_opens_by_itself_once_and_escape_dismisses_it() {
    let mut app = app(vec![]);
    app.onboarding_sync();
    assert!(app.onboarding_visible());
    drop(app.update(Message::DismissLayer));
    assert!(app.onboarding.dismissed);
    app.onboarding.dismissed = false;
    app.onboarding_sync();
    assert!(!app.onboarding_visible());
}

#[test]
fn pairing_from_setup_leaves_the_device_named() {
    let mut app = app(vec![]);
    let checklist = open(&mut app);
    onb(&mut app, OnbMsg::Open(checklist, Step::Master));
    let form = app.layers.focus_key().unwrap();
    let id = master(1);
    app.connection.masters = vec![entry(id, MasterPhase::Ready)];
    app.onboarding_paired(id, form);
    let mut saved = crate::persist::WorkspaceState::default();
    app.onboarding.save_workspace(&mut saved);
    assert_eq!(saved.selected_setup_master, Some(id));
    assert_eq!(
        app.onboarding_facts().status(Step::Device),
        crate::onboarding::Status::Done
    );
}
