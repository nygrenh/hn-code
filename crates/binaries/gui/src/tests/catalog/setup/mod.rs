//! Guided model setup validates transitions without consuming credentials.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::app::Message;
use crate::connection::SecretText;
use crate::profiles::{ProfilesMsg, SetupStep};

use super::demo;
use super::profiles::openai;

#[test]
fn guided_setup_rejects_missing_provider_and_model_and_preserves_key() {
    let (mut app, recorder) = demo();
    let mut send = |message| {
        drop(app.update(Message::Profiles(message)));
    };
    send(ProfilesMsg::Open);
    send(ProfilesMsg::Next);
    assert_eq!(
        app.profiles.as_ref().unwrap().step,
        Some(SetupStep::Provider)
    );
    drop(app.update(Message::Profiles(ProfilesMsg::Kind(openai()))));
    drop(
        app.update(Message::Profiles(ProfilesMsg::Secret(SecretText::new(
            "private-key".into(),
        )))),
    );
    drop(app.update(Message::Profiles(ProfilesMsg::Next)));
    assert_eq!(app.profiles.as_ref().unwrap().step, Some(SetupStep::Model));
    drop(app.update(Message::Profiles(ProfilesMsg::Next)));
    assert_eq!(app.profiles.as_ref().unwrap().step, Some(SetupStep::Model));
    assert!(!app.profiles.as_ref().unwrap().secret.is_blank());
    drop(app.update(Message::Profiles(ProfilesMsg::Model("gpt-test".into()))));
    drop(app.update(Message::Profiles(ProfilesMsg::Next)));
    assert_eq!(app.profiles.as_ref().unwrap().step, Some(SetupStep::Review));
    assert!(recorder.take().is_empty());
    drop(app.update(Message::Profiles(ProfilesMsg::Back)));
    assert_eq!(app.profiles.as_ref().unwrap().step, Some(SetupStep::Model));
    drop(app.update(Message::Profiles(ProfilesMsg::Close)));
    assert!(app.profiles.is_none());
    assert!(!format!("{app:?}").contains("private-key"));
}

fn send(app: &mut crate::app::App, message: ProfilesMsg) {
    drop(app.update(Message::Profiles(message)));
}

#[test]
fn guided_submission_freezes_navigation_and_rejection_clears_credentials() {
    use client_state::view::{
        ClientEvent, IntentFailure, IntentStatus, RpcCode, RpcFailure, RpcFailureDetail,
    };

    let (mut app, recorder) = demo();
    send(&mut app, ProfilesMsg::Open);
    send(&mut app, ProfilesMsg::Kind(openai()));
    send(
        &mut app,
        ProfilesMsg::Secret(SecretText::new("private-key".into())),
    );
    send(&mut app, ProfilesMsg::Next);
    send(&mut app, ProfilesMsg::Model("gpt-test".into()));
    send(&mut app, ProfilesMsg::Next);
    send(&mut app, ProfilesMsg::Submit);
    let sent = recorder.take();
    assert_eq!(sent.len(), 1);
    let form = app.profiles.as_ref().unwrap();
    assert!(form.adding);
    assert!(form.secret.is_blank());
    for message in [ProfilesMsg::Back, ProfilesMsg::Next, ProfilesMsg::Submit] {
        send(&mut app, message);
        assert_eq!(app.profiles.as_ref().unwrap().step, Some(SetupStep::Review));
    }
    assert!(recorder.take().is_empty());
    drop(app.update(Message::Client(ClientEvent::Intent {
        id: sent[0].0,
        status: IntentStatus::Failed(IntentFailure::Rejected(RpcFailure {
            code: RpcCode::InvalidRequest,
            message: "model unavailable".into(),
            retry_after_ms: None,
            detail: RpcFailureDetail::None,
        })),
    })));
    let form = app.profiles.as_ref().unwrap();
    assert!(!form.adding);
    assert!(form.secret.is_blank());
    assert_eq!(form.model, "gpt-test");
    assert!(form.note.as_ref().unwrap().contains("Profile not added"));
    send(&mut app, ProfilesMsg::Back);
    assert_eq!(app.profiles.as_ref().unwrap().step, Some(SetupStep::Model));
    assert!(!format!("{app:?}").contains("private-key"));
}

#[test]
fn invalid_provider_url_stays_on_provider_without_sending_or_dropping_key() {
    let (mut app, recorder) = demo();
    send(&mut app, ProfilesMsg::Open);
    send(&mut app, ProfilesMsg::Kind(openai()));
    send(
        &mut app,
        ProfilesMsg::Secret(SecretText::new("private-key".into())),
    );
    send(
        &mut app,
        ProfilesMsg::BaseUrl("ftp://provider.example".into()),
    );
    send(&mut app, ProfilesMsg::Next);
    let form = app.profiles.as_ref().unwrap();
    assert_eq!(form.step, Some(SetupStep::Provider));
    assert!(!form.secret.is_blank());
    assert!(form.note.as_ref().unwrap().contains("base URL"));
    assert!(recorder.take().is_empty());
    send(&mut app, ProfilesMsg::Submit);
    assert!(app.profiles.as_ref().unwrap().secret.is_blank());
    assert!(recorder.take().is_empty());
}

#[test]
fn guided_openai_reasoning_off_is_explicit_and_invalid_kind_settings_are_not_sent() {
    use crate::profiles::{ParamsMsg, ReasoningMode};
    use client_state::view::{Intent, Mutation, ProviderView, ReasoningChoice, ReasoningLevel};

    let (mut app, recorder) = demo();
    send(&mut app, ProfilesMsg::Open);
    send(&mut app, ProfilesMsg::Kind(openai()));
    send(&mut app, ProfilesMsg::Next);
    send(&mut app, ProfilesMsg::Model("gpt-test".into()));
    send(&mut app, ProfilesMsg::Next);
    for changes in [
        vec![
            ParamsMsg::Mode(ReasoningMode::Budget),
            ParamsMsg::Budget("2048".into()),
        ],
        vec![
            ParamsMsg::Mode(ReasoningMode::Effort),
            ParamsMsg::Effort(ReasoningLevel::XHigh),
        ],
        vec![
            ParamsMsg::Mode(ReasoningMode::Default),
            ParamsMsg::Hidden(true),
        ],
    ] {
        for change in changes {
            send(&mut app, ProfilesMsg::Params(change));
        }
        send(&mut app, ProfilesMsg::Submit);
        assert!(recorder.take().is_empty());
        assert!(!app.profiles.as_ref().unwrap().adding);
        assert!(app.profiles.as_ref().unwrap().note.is_some());
    }
    send(&mut app, ProfilesMsg::Params(ParamsMsg::Hidden(false)));
    send(
        &mut app,
        ProfilesMsg::Params(ParamsMsg::Mode(ReasoningMode::Off)),
    );
    drop(app.view());
    send(&mut app, ProfilesMsg::Submit);
    let sent = recorder.take();
    assert_eq!(sent.len(), 1);
    assert!(matches!(
        &sent[0].1,
        Intent::Mutate(Mutation::AddProfile { provider: ProviderView::OpenAi, params, .. })
            if params.reasoning == ReasoningChoice::Off
    ));
}
