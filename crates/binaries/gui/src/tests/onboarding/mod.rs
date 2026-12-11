//! Setup progression derived from state, resume, skip, the checklist and the routing hook.
use crate::prelude::*;

use std::sync::{Arc, Mutex, PoisonError};

use client_runtime::re_exports::{MasterId, MasterState};
use client_state::re_exports::{DeviceId, ProfileId};
use client_state::view::{
    ClientEvent, DeviceView, Intent, IntentId, MasterPhase, Mutation, ProfileParams, ProfileView,
    ProviderView, Q,
};

use crate::app::{App, Message};
use crate::connection::{ConnMsg, MasterEntry};
use crate::live::IntentSink;
use crate::model::Model;
use crate::onboarding::{
    Facts, Hold, MasterFact, OnbMsg, Route, Screen, Status, Step, checklist, derive,
};
use crate::persist::UiState;
use crate::wizard::Nav;

fn master() -> MasterId {
    MasterId::from_bytes([7; 32])
}

fn remote_count(count: usize) -> client_state::view::Remote<usize> {
    client_state::view::Remote {
        value: Some(count),
        ..Default::default()
    }
}

fn fact() -> MasterFact {
    MasterFact {
        id: master(),
        label: "Home".into(),
        ready: true,
        profiles: remote_count(0),
        list_fetch: client_state::view::Fetch::Idle,
        lists_loaded: true,
        projects: 0,
        sessions: 0,
    }
}

fn facts(f: impl FnOnce(&mut MasterFact)) -> Facts {
    let mut m = fact();
    f(&mut m);
    Facts {
        masters: 1,
        device_pending: false,
        primary: Some(m),
    }
}

#[test]
fn progress_follows_the_first_missing_piece() {
    let none = Facts {
        masters: 0,
        device_pending: false,
        primary: None,
    };
    assert_eq!(derive(&none), (Step::Master, None));
    assert_eq!(derive(&facts(|_| {})), (Step::Model, None));
    let model = |m: &mut MasterFact| m.profiles = remote_count(1);
    assert_eq!(derive(&facts(model)), (Step::Project, None));
    let project = |m: &mut MasterFact| {
        model(m);
        m.projects = 1;
    };
    assert_eq!(derive(&facts(project)), (Step::Session, None));
    let session = |m: &mut MasterFact| {
        project(m);
        m.sessions = 1;
    };
    assert_eq!(derive(&facts(session)), (Step::Done, None));
}

#[test]
fn the_device_name_comes_right_after_pairing() {
    let mut f = facts(|_| {});
    f.device_pending = true;
    assert_eq!(derive(&f).0, Step::Device);
}

#[test]
fn loading_failed_and_offline_are_not_reported_as_missing() {
    let loading = facts(|m| m.profiles = client_state::view::Remote::default());
    assert_eq!(derive(&loading), (Step::Model, Some(Hold::Loading)));
    let failed = facts(|m| {
        m.profiles = client_state::view::Remote {
            fetch: client_state::view::Fetch::Failed(client_state::view::IntentFailure::Timeout),
            ..Default::default()
        }
    });
    assert_eq!(derive(&failed), (Step::Model, Some(Hold::Failed)));
    let offline = facts(|m| m.ready = false);
    assert_eq!(derive(&offline), (Step::Model, Some(Hold::Offline)));
    let lists = facts(|m| {
        m.profiles = remote_count(1);
        m.lists_loaded = false;
    });
    assert_eq!(derive(&lists), (Step::Model, Some(Hold::Loading)));
}

#[test]
fn a_returning_user_never_sees_setup_flash_while_connecting() {
    let cached = facts(|m| {
        m.ready = false;
        m.profiles = client_state::view::Remote::default();
        m.sessions = 3;
    });
    assert_eq!(derive(&cached), (Step::Done, None));
}

#[test]
fn the_checklist_marks_each_line_and_keeps_unknown_apart() {
    let lines = checklist(&facts(|m| m.profiles = remote_count(1)));
    let statuses: Vec<Status> = lines.iter().map(|(_, s)| *s).collect();
    assert_eq!(
        statuses,
        [
            Status::Done,
            Status::Done,
            Status::Done,
            Status::Todo,
            Status::Todo
        ]
    );
    let held = checklist(&facts(|m| m.ready = false));
    assert_eq!(held[2].1, Status::Unknown);
    assert_eq!(held[0].1, Status::Done);
}

#[derive(Debug, Default)]
struct Recorder(Mutex<Vec<Intent>>);

impl IntentSink for Recorder {
    fn submit(&self, intent: Intent) -> Result<IntentId, Error> {
        let mut sent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        sent.push(intent);
        Ok(IntentId::new(sent.len() as u64))
    }
}

fn entry(phase: MasterPhase) -> MasterEntry {
    MasterEntry {
        id: master(),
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

/// A restarted app with one connected master whose lists were read.
fn restarted() -> (App, Arc<Recorder>) {
    let recorder = Arc::new(Recorder::default());
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    app.sink = Some(Arc::clone(&recorder) as Arc<dyn IntentSink>);
    app.connection.masters = vec![entry(MasterPhase::Ready)];
    app.catalog.requested.insert(master());
    std::sync::Arc::make_mut(&mut app.model).list.loaded = true;
    profile_read(&mut app, master(), vec![]);
    app.onboarding.enabled = true;
    (app, recorder)
}

fn profile_read(app: &mut App, master: MasterId, profiles: Vec<ProfileView>) {
    Arc::make_mut(&mut app.model).set_read(
        client_state::view::ReadRequest::ListProfiles(master),
        Ok(client_state::view::IntentReply::Profiles {
            profiles,
            title_profile: None,
        }),
    );
}

fn screen(app: &App) -> Screen {
    app.onboarding_screen()
}

fn sync(app: &mut App) {
    app.onboarding_sync();
}

fn onb(app: &mut App, m: OnbMsg) {
    drop(app.update(Message::Onboarding(m)));
    sync(app);
}

#[test]
fn closing_and_reopening_resumes_at_the_model_step() {
    let (mut app, _) = restarted();
    sync(&mut app);
    assert_eq!(screen(&app), Screen::Step(Step::Model, None));
    assert_eq!(app.onboarding.flow.current(), Step::Model.index());
    // A fresh app over the same state lands on the same step.
    let (again, _) = restarted();
    assert_eq!(screen(&again), Screen::Step(Step::Model, None));
}

fn profile(master: MasterId) -> ProfileView {
    ProfileView {
        id: Q::new(master, ProfileId::from_bytes([1; 16])),
        name: "main".into(),
        provider: ProviderView::OpenAi,
        model: "m".into(),
        base_url: None,
        params: ProfileParams::default(),
        has_secret: true,
        revision: 1,
    }
}

#[test]
fn a_model_profile_moves_setup_to_the_project_step() {
    let (mut app, _) = restarted();
    profile_read(&mut app, master(), vec![profile(master())]);
    sync(&mut app);
    assert_eq!(screen(&app), Screen::Step(Step::Project, None));
}

#[test]
fn offers_still_loading_hold_the_step_instead_of_claiming_nothing_exists() {
    let (mut app, _) = restarted();
    app.catalog.requested.clear();
    Arc::make_mut(&mut app.model).reads.clear();
    assert_eq!(screen(&app), Screen::Step(Step::Model, Some(Hold::Loading)));
    let blocked = app
        .onboarding_blocked(Step::Model, Some(Hold::Loading))
        .unwrap();
    assert!(blocked.contains("Home"), "{blocked}");
    app.catalog.requested.insert(master());
    Arc::make_mut(&mut app.model).set_read(
        client_state::view::ReadRequest::ListProfiles(master()),
        Err(client_state::view::IntentFailure::Timeout),
    );
    assert_eq!(screen(&app), Screen::Step(Step::Model, Some(Hold::Failed)));
}

#[test]
fn skip_hides_setup_and_the_checklist_brings_it_back() {
    let (mut app, _) = restarted();
    sync(&mut app);
    onb(&mut app, OnbMsg::Nav(Nav::Esc));
    assert_eq!(screen(&app), Screen::Hidden);
    assert_ne!(derive(&app.onboarding_facts()).0, Step::Done);
    onb(&mut app, OnbMsg::OpenChecklist);
    assert_eq!(screen(&app), Screen::Checklist);
    drop(app.view());
    onb(&mut app, OnbMsg::Nav(Nav::Esc));
    assert_eq!(screen(&app), Screen::Hidden);
    onb(&mut app, OnbMsg::OpenChecklist);
    onb(&mut app, OnbMsg::Resume);
    assert_eq!(screen(&app), Screen::Step(Step::Model, None));
}

#[test]
fn without_a_master_setup_cannot_be_skipped_and_asks_before_discarding() {
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    app.onboarding.enabled = true;
    sync(&mut app);
    assert_eq!(screen(&app), Screen::Step(Step::Master, None));
    onb(&mut app, OnbMsg::Nav(Nav::Esc));
    assert_eq!(screen(&app), Screen::Step(Step::Master, None));
    drop(app.update(Message::Connection(ConnMsg::InviteText(
        crate::connection::SecretText::new("hn-code://pair?x".into()),
    ))));
    onb(&mut app, OnbMsg::Nav(Nav::Esc));
    assert!(app.layers.confirmation().is_some());
    onb(&mut app, OnbMsg::Nav(Nav::Esc));
    assert!(!app.layers.confirmation().is_some(), "esc keeps editing");
}

#[test]
fn pairing_confirms_the_device_name_and_sends_a_rename_only_when_changed() {
    let (mut app, recorder) = restarted();
    sync(&mut app);
    let paired = ClientEvent::Paired {
        master: master(),
        device: DeviceId::from_bytes([3; 32]),
        device_name: "laptop".into(),
    };
    drop(app.update(Message::Client(paired)));
    sync(&mut app);
    assert_eq!(screen(&app), Screen::Step(Step::Device, None));
    assert_eq!(app.device_name_shown(), "laptop");
    onb(&mut app, OnbMsg::DeviceName("  ".into()));
    assert_eq!(
        app.onboarding_blocked(Step::Device, None).as_deref(),
        Some("Enter a name for this device")
    );
    onb(&mut app, OnbMsg::Nav(Nav::Primary));
    assert_eq!(screen(&app), Screen::Step(Step::Device, None), "blocked");
    onb(&mut app, OnbMsg::DeviceName("desk".into()));
    onb(&mut app, OnbMsg::Nav(Nav::Primary));
    assert_eq!(screen(&app), Screen::Step(Step::Model, None));
    let sent = std::mem::take(&mut *recorder.0.lock().unwrap());
    let renames: Vec<_> = sent
        .iter()
        .filter(
            |i| matches!(i, Intent::Mutate(Mutation::RenameDevice { name, .. }) if name == "desk"),
        )
        .collect();
    assert_eq!(renames.len(), 1);
}

#[test]
fn keeping_the_device_name_sends_nothing() {
    let (mut app, recorder) = restarted();
    app.onboarding.active = true;
    drop(app.update(Message::Client(ClientEvent::Paired {
        master: master(),
        device: DeviceId::from_bytes([3; 32]),
        device_name: "laptop".into(),
    })));
    sync(&mut app);
    onb(&mut app, OnbMsg::Nav(Nav::Primary));
    assert_eq!(screen(&app), Screen::Step(Step::Model, None));
    assert!(recorder.0.lock().unwrap().is_empty());
}

#[test]
fn the_routing_hook_opens_the_page_of_each_step() {
    let (mut app, _) = restarted();
    assert_eq!(
        Route::of(Step::Model, master()),
        Some(Route::Model(master()))
    );
    assert_eq!(Route::of(Step::Master, master()), None);
    onb(&mut app, OnbMsg::Nav(Nav::Primary));
    assert_eq!(app.layers.profiles().unwrap().master, Some(master()));
    app.layers.set_profiles(None);
    drop(app.open_route(Route::Project(master())));
    assert!(app.layers.wizard().is_some());
}

/// The demo's projects and sessions behind one connected master with a profile.
fn finished() -> (App, MasterId) {
    let model = crate::demo::model().unwrap();
    let id = model.masters[0].id;
    let mut app = App::new(model, UiState::default(), true, None);
    let mut row = entry(MasterPhase::Ready);
    row.id = id;
    app.connection.masters = vec![row];
    app.catalog.requested.insert(id);
    profile_read(&mut app, id, vec![profile(id)]);
    app.onboarding.enabled = true;
    (app, id)
}

#[test]
fn a_finished_setup_shows_done_once_then_stays_out_of_the_way() {
    let (mut app, _) = finished();
    assert_eq!(
        screen(&app),
        Screen::Hidden,
        "a returning user sees the window"
    );
    app.onboarding.active = true;
    assert_eq!(screen(&app), Screen::Done);
    drop(crate::onboarding::view_of(
        &app,
        app.view_ctx(),
        Screen::Done,
    ));
    onb(&mut app, OnbMsg::Nav(Nav::Primary));
    assert_eq!(screen(&app), Screen::Hidden);
    assert!(!app.onboarding.active);
    assert!(app.active.is_some());
}

#[test]
fn the_palette_offers_setup_and_add_master_outside_appearance() {
    use crate::palette::{Cmd, Section};
    let (app, _) = restarted();
    let entries = app.palette_entries();
    for cmd in [Cmd::Setup, Cmd::AddMaster, Cmd::Profiles] {
        let entry = entries.iter().find(|e| e.cmd == cmd).unwrap();
        assert_eq!(entry.section, Section::Setup);
        assert!(!entry.detail.is_empty());
    }
    assert!(matches!(Cmd::Setup.press(), Message::Command(Cmd::Setup)));
}

#[test]
fn every_screen_builds() {
    let (mut app, _) = restarted();
    let build = |app: &App| {
        for screen in [
            Screen::Step(Step::Master, None),
            Screen::Step(Step::Device, None),
            Screen::Step(Step::Model, Some(Hold::Offline)),
            Screen::Step(Step::Project, Some(Hold::Failed)),
            Screen::Step(Step::Session, None),
            Screen::Done,
            Screen::Checklist,
        ] {
            drop(crate::onboarding::view_of(app, app.view_ctx(), screen));
        }
    };
    build(&app);
    Arc::make_mut(&mut app.model).set_read(
        client_state::view::ReadRequest::ListProfiles(master()),
        Err(client_state::view::IntentFailure::Timeout),
    );
    app.connection.masters = vec![entry(MasterPhase::Disconnected)];
    build(&app);
    app.connection.masters.clear();
    build(&app);
}
