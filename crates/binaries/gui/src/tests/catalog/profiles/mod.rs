//! The profile wizard creates a profile, then stores its key; a typed key is
//! never lost to a local or server failure.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::ProfileId;
use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, Mutation,
    ProfileParams, ProfileView, ProviderKind, ProviderView, Q, Replayed, RpcCode, RpcFailure,
    RpcFailureDetail, SecretBytes,
};

use crate::app::{App, Message};
use crate::connection::SecretText;
use crate::profiles::{KindChoice, ProfilesMsg};
use crate::wizard::{Nav, PhaseState, Submission};

use super::{Recorder, demo, reply, two_masters};

pub(super) const KEY: &str = "sk-very-secret-key";

pub(super) fn pm(app: &mut App, m: ProfilesMsg) {
    drop(app.update(Message::Profiles(m)));
}

pub(super) fn nav(app: &mut App, nav: Nav) {
    pm(app, ProfilesMsg::Nav(nav));
}

pub(super) fn openai() -> KindChoice {
    KindChoice(ProviderKind::OpenAi, "OpenAI-compatible".into())
}

/// Opens the wizard and fills an OpenAI-compatible draft.
pub(super) fn fill(app: &mut App, model: &str, base_url: &str) {
    pm(app, ProfilesMsg::Add);
    pm(app, ProfilesMsg::Name(" fast ".into()));
    pm(app, ProfilesMsg::Kind(openai()));
    pm(app, ProfilesMsg::Model(model.into()));
    pm(app, ProfilesMsg::BaseUrl(base_url.into()));
    pm(
        app,
        ProfilesMsg::Secret(SecretText::new(format!(" {KEY} "))),
    );
}

pub(super) fn key_kept(app: &App) -> bool {
    !app.layers.profiles().unwrap().secret.is_blank()
}

fn assert_key_dropped(app: &App) {
    let form = app.layers.profiles().unwrap();
    assert!(form.secret.is_blank());
    assert!(!format!("{form:?} {app:?}").contains(KEY));
}

pub(super) fn only_intent(recorder: &Recorder) -> (IntentId, Intent) {
    let mut sent = recorder.take();
    assert_eq!(sent.len(), 1, "{sent:?}");
    sent.remove(0)
}

fn sent_add(recorder: &Recorder) -> (IntentId, Mutation) {
    match only_intent(recorder) {
        (id, Intent::Mutate(add @ Mutation::AddProfile { .. })) => (id, add),
        other => panic!("an add, got {other:?}"),
    }
}

pub(super) fn profile(master: client_state::re_exports::MasterId) -> ProfileView {
    ProfileView {
        id: Q::new(master, ProfileId::from_bytes([7; 16])),
        name: "fast".into(),
        provider: ProviderView::OpenAi,
        model: "gpt-test".into(),
        base_url: None,
        params: ProfileParams::default(),
        has_secret: false,
        revision: 1,
    }
}

pub(super) fn fail(app: &mut App, id: IntentId, message: &str) {
    let failure = IntentFailure::Rejected(RpcFailure {
        code: RpcCode::InvalidRequest,
        message: message.into(),
        retry_after_ms: None,
        detail: RpcFailureDetail::None,
    });
    let status = IntentStatus::Failed(failure);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
}

fn phase_states(app: &App) -> Vec<PhaseState> {
    let form = app.layers.profiles().unwrap();
    form.flow
        .submission
        .phases()
        .iter()
        .map(|p| p.state.clone())
        .collect()
}

#[test]
fn a_profile_is_created_then_its_key_is_stored_and_dropped() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    fill(&mut app, "gpt-test", "");
    drop(app.view());
    app.profile_submit();
    let (id, add) = sent_add(&recorder);
    assert_eq!(
        add,
        Mutation::AddProfile {
            master,
            name: "fast".into(),
            provider: ProviderView::OpenAi,
            model: "gpt-test".into(),
            base_url: None,
            params: ProfileParams::default(),
            secret: None,
        }
    );
    assert!(key_kept(&app), "the key waits until the master stored it");
    assert!(!format!("{add:?}").contains(KEY));
    // A second submit while one runs sends nothing.
    app.profile_submit();
    assert!(recorder.take().is_empty());
    let created = profile(master);
    reply(
        &mut app,
        id,
        IntentReply::Profile(created.clone(), Replayed::No),
    );
    assert!(app.catalog.offers[&master].profiles.contains(&created));
    let (id, set) = only_intent(&recorder);
    assert_eq!(
        set,
        Intent::Mutate(Mutation::SetProfileSecret {
            master,
            profile: *created.id.id(),
            secret: SecretBytes::new(KEY.as_bytes().to_vec()),
        })
    );
    let stored = ProfileView {
        has_secret: true,
        revision: 2,
        ..created
    };
    reply(&mut app, id, IntentReply::Profile(stored, Replayed::No));
    assert!(matches!(
        app.layers.profiles().unwrap().flow.submission,
        Submission::Done
    ));
    assert_key_dropped(&app);
    drop(app.view());
}

#[test]
fn a_rejected_create_keeps_the_key_and_retry_sends_it_again() {
    let (mut app, recorder) = demo();
    fill(&mut app, "gpt", "https://llm.example");
    app.profile_submit();
    let (id, _) = sent_add(&recorder);
    fail(&mut app, id, "unknown provider");
    assert!(key_kept(&app));
    let states = phase_states(&app);
    let PhaseState::Failed(cause) = &states[0] else {
        panic!("a failed phase, got {states:?}");
    };
    let text = cause.text();
    assert!(!text.contains("unknown provider"), "{text}");
    assert_eq!(app.layers.profiles().unwrap().name, " fast ");
    drop(app.view());
    nav(&mut app, Nav::Primary);
    let (_, add) = sent_add(&recorder);
    assert!(matches!(add, Mutation::AddProfile { .. }));
    assert!(key_kept(&app));
}

#[test]
fn a_failed_key_store_retries_only_the_key_and_never_creates_twice() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    fill(&mut app, "gpt-test", "");
    app.profile_submit();
    let (id, _) = sent_add(&recorder);
    let created = profile(master);
    reply(&mut app, id, IntentReply::Profile(created, Replayed::No));
    let (id, _) = only_intent(&recorder);
    fail(&mut app, id, "storage offline");
    assert!(key_kept(&app));
    assert_eq!(
        phase_states(&app)[0],
        PhaseState::Done,
        "the profile exists"
    );
    // Retrying sends the key only.
    nav(&mut app, Nav::Primary);
    let (id, intent) = only_intent(&recorder);
    assert!(matches!(
        intent,
        Intent::Mutate(Mutation::SetProfileSecret { .. })
    ));
    fail(&mut app, id, "storage offline");
    // Going back and submitting again must not add a second profile.
    nav(&mut app, Nav::Back);
    assert!(key_kept(&app));
    app.profile_submit();
    let (_, intent) = only_intent(&recorder);
    assert!(matches!(
        intent,
        Intent::Mutate(Mutation::SetProfileSecret { .. })
    ));
}

#[test]
fn invalid_input_is_refused_locally_and_the_key_stays() {
    let (mut app, recorder) = demo();
    for (model, base_url) in [("", ""), ("gpt", "ftp://x"), ("gpt", "localhost")] {
        fill(&mut app, model, base_url);
        app.profile_submit();
        assert!(recorder.take().is_empty(), "{model:?} {base_url:?}");
        assert!(app.layers.profiles().unwrap().note.is_some());
        assert!(key_kept(&app));
    }
    pm(&mut app, ProfilesMsg::Name("x".repeat(65)));
    pm(&mut app, ProfilesMsg::Model("gpt".into()));
    pm(&mut app, ProfilesMsg::BaseUrl(String::new()));
    app.profile_submit();
    assert!(recorder.take().is_empty());
    assert!(key_kept(&app));
}

#[test]
fn several_masters_need_one_chosen() {
    let (model, _other) = two_masters();
    let (mut app, recorder) = super::app_with(model);
    fill(&mut app, "gpt", "");
    app.profile_submit();
    assert!(recorder.take().is_empty());
    let note = app
        .layers
        .profiles()
        .unwrap()
        .note
        .as_ref()
        .map(|note| crate::errors::wording_text(note.wording()))
        .unwrap();
    assert!(note.starts_with("Choose which master"), "{note}");
    let form = app.layers.profiles().unwrap();
    let why = app.profile_blocked(form).unwrap();
    assert!(why.contains("master"), "{why}");
}

#[test]
fn done_leads_to_a_project_and_close_leaves() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    for use_it in [true, false] {
        fill(&mut app, "gpt-test", "");
        pm(&mut app, ProfilesMsg::Secret(SecretText::default()));
        app.profile_submit();
        let (id, _) = sent_add(&recorder);
        let created = ProfileView {
            id: Q::new(master, ProfileId::from_bytes([8; 16])),
            ..profile(master)
        };
        reply(&mut app, id, IntentReply::Profile(created, Replayed::No));
        assert!(matches!(
            app.layers.profiles().unwrap().flow.submission,
            Submission::Done
        ));
        drop(app.view());
        nav(&mut app, if use_it { Nav::Primary } else { Nav::Esc });
        assert!(app.layers.profiles().is_none());
        assert_eq!(app.layers.wizard().is_some(), use_it);
        app.layers.set_wizard(None);
        let refreshes = recorder.take();
        assert!(refreshes.iter().any(|(_, intent)| matches!(
            intent,
            Intent::Read(client_state::view::ReadRequest::ListProfiles(_))
        )));
    }
}

#[test]
fn a_timed_out_create_adopts_the_profile_found_by_name_instead_of_adding_twice() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    fill(&mut app, "gpt-test", "");
    pm(&mut app, ProfilesMsg::Name("fast".into()));
    app.profile_submit();
    let (id, _) = sent_add(&recorder);
    let status = IntentStatus::Failed(IntentFailure::Timeout);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
    assert!(app.layers.profiles().unwrap().unsure);
    recorder.take();
    let made = profile(master);
    drop(app.view());
    nav(&mut app, Nav::Primary);
    // The retry waits for the refreshed list instead of sending anything.
    let sent = recorder.take();
    assert!(!sent.iter().any(|(_, i)| matches!(i, Intent::Mutate(_))));
    let read = sent
        .iter()
        .find(|(_, i)| {
            matches!(
                i,
                Intent::Read(client_state::view::ReadRequest::ListProfiles(_))
            )
        })
        .expect("a refresh")
        .0;
    assert!(app.layers.profiles().unwrap().checking.is_some());
    drop(app.view());
    let listed = |profiles| IntentReply::Profiles {
        profiles,
        title_profile: None,
    };
    reply(&mut app, read, listed(vec![made.clone()]));
    let (_, intent) = only_intent(&recorder);
    assert!(
        matches!(
            intent,
            Intent::Mutate(Mutation::SetProfileSecret { profile, .. }) if profile == *made.id.id()
        ),
        "only the key is sent"
    );
}

#[test]
fn a_retry_after_an_unanswered_create_adds_only_when_the_list_lacks_it() {
    let (mut app, recorder) = demo();
    fill(&mut app, "gpt-test", "");
    pm(&mut app, ProfilesMsg::Name("fast".into()));
    app.profile_submit();
    let (id, _) = sent_add(&recorder);
    let status = IntentStatus::Failed(IntentFailure::Timeout);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
    recorder.take();
    nav(&mut app, Nav::Primary);
    let read = recorder
        .take()
        .into_iter()
        .find(|(_, i)| {
            matches!(
                i,
                Intent::Read(client_state::view::ReadRequest::ListProfiles(_))
            )
        })
        .expect("a refresh")
        .0;
    let none = IntentReply::Profiles {
        profiles: vec![],
        title_profile: None,
    };
    reply(&mut app, read, none);
    sent_add(&recorder);
}

#[test]
fn leaving_the_model_page_returns_to_the_session_wizard() {
    use crate::projects::wizard::{Kind, WizardMsg};
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    drop(
        app.update(Message::Catalog(crate::projects::CatalogMsg::Wizard(
            WizardMsg::Open(Kind::Session),
        ))),
    );
    drop(app.wizard_msg(WizardMsg::AddModel));
    drop(app.open_route(crate::onboarding::Route::Model(master)));
    fill(&mut app, "gpt-test", "");
    pm(&mut app, ProfilesMsg::Secret(SecretText::default()));
    app.profile_submit();
    let (id, _) = sent_add(&recorder);
    reply(
        &mut app,
        id,
        IntentReply::Profile(profile(master), Replayed::No),
    );
    drop(app.view());
    nav(&mut app, Nav::Primary);
    assert!(app.layers.profiles().is_none());
    let wizard = app.layers.wizard().unwrap();
    assert_eq!(
        wizard.kind,
        Kind::Session,
        "the session wizard is not replaced"
    );
    drop(app.view());
}
