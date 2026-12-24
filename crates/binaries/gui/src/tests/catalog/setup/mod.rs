//! Setup shows only when needed, finds a server, and starts the first session.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::{demo, read_reply, reply};
use crate::app::Message;
use crate::launch::Owner;
use crate::setup::{Detect, FoundState, SetupMsg, Source};
use client_state::view::{
    Intent, IntentReply, LOCAL_SERVER_CANDIDATES, LocalModelListStatus, LocalModelView, Mutation,
    ProbedLocalModelsView, ReadRequest, Replayed,
};

fn no_profiles(app: &mut crate::app::App) {
    let master = app.model.masters[0].id;
    read_reply(
        app,
        ReadRequest::ListProfiles(master),
        Ok(IntentReply::Profiles {
            profiles: vec![],
            title_profile: None,
            servers: Vec::new(),
        }),
    );
}

fn probed(status: LocalModelListStatus, models: &[&str]) -> IntentReply {
    IntentReply::ProbedLocalModels(Box::new(ProbedLocalModelsView {
        status,
        models: models
            .iter()
            .map(|id| LocalModelView {
                id: (*id).into(),
                context_window_tokens: Some(8192),
            })
            .collect(),
    }))
}

fn probes(
    sent: Vec<(client_state::view::IntentId, Intent)>,
) -> Vec<(client_state::view::IntentId, String)> {
    sent.into_iter()
        .filter_map(|(id, intent)| match intent {
            Intent::ProbeLocalModels { base_url, .. } => Some((id, base_url)),
            _ => None,
        })
        .collect()
}

#[test]
fn nothing_is_probed_while_the_master_models_are_unknown() {
    let (mut app, recorder) = demo();
    drop(app.update(Message::Noop));
    assert!(probes(recorder.take()).is_empty());
    assert!(matches!(app.setup.detect, Detect::Idle));
}

#[test]
fn a_ready_master_without_models_asks_every_candidate_at_once() {
    let (mut app, recorder) = demo();
    no_profiles(&mut app);
    let sent = probes(recorder.take());
    let urls: Vec<_> = sent.iter().map(|(_, url)| url.as_str()).collect();
    assert_eq!(urls, LOCAL_SERVER_CANDIDATES);
    assert!(app.setup_needed());
    assert!(matches!(app.setup.detect, Detect::Scanning { .. }));
}

#[test]
fn nothing_found_when_no_candidate_lists_models() {
    let (mut app, recorder) = demo();
    no_profiles(&mut app);
    for (id, _) in probes(recorder.take()) {
        reply(&mut app, id, probed(LocalModelListStatus::Unavailable, &[]));
    }
    assert!(matches!(app.setup.detect, Detect::NotFound));
}

#[test]
fn the_server_with_models_wins_and_start_creates_the_profile_first() {
    let (mut app, recorder) = demo();
    no_profiles(&mut app);
    let asked = probes(recorder.take());
    for (index, (id, _)) in asked.iter().enumerate() {
        let answer = if index == 1 {
            probed(LocalModelListStatus::Listed, &["qwen", "llama"])
        } else {
            probed(LocalModelListStatus::Unavailable, &[])
        };
        reply(&mut app, *id, answer);
    }
    assert!(matches!(
        &app.setup.detect,
        Detect::Found { url, state: FoundState::Listed { .. } } if url == LOCAL_SERVER_CANDIDATES[1]
    ));
    app.setup_folder(crate::folder_pick::Picked {
        path: "/work/web".into(),
        name: "web".into(),
        head: None,
    });
    drop(app.update(Message::Setup(SetupMsg::Start)));
    let sent = recorder.take();
    let (_, intent) = sent.last().expect("a request");
    assert!(matches!(
        intent,
        Intent::MutateKeyed { mutation: Mutation::AddProfile { model, secret: None, .. }, .. } if model == "qwen"
    ));
    assert!(
        app.setup
            .launch
            .as_ref()
            .is_some_and(|launch| launch.busy())
    );
    assert!(app.setup_needed());
}

#[test]
fn a_server_that_wants_a_key_asks_for_it_and_checks_it_before_use() {
    let (mut app, recorder) = demo();
    no_profiles(&mut app);
    for (index, (id, _)) in probes(recorder.take()).iter().enumerate() {
        let status = if index == 0 {
            LocalModelListStatus::AuthenticationFailed
        } else {
            LocalModelListStatus::Unavailable
        };
        reply(&mut app, *id, probed(status, &[]));
    }
    app.setup.profile().unwrap_err();
    drop(app.update(Message::Setup(SetupMsg::CheckKey)));
    assert!(recorder.take().is_empty(), "a blank key is not sent");
    drop(app.update(Message::Setup(SetupMsg::Key(
        crate::connection::SecretText::new("sk-test-key".into()),
    ))));
    drop(app.update(Message::Setup(SetupMsg::CheckKey)));
    let sent = recorder.take();
    assert!(matches!(
        sent.last(),
        Some((
            _,
            Intent::ProbeLocalModels {
                secret: Some(_),
                ..
            }
        ))
    ));
    assert!(!format!("{:?}", app.setup).contains("sk-test-key"));
    let (id, _) = sent.last().unwrap();
    reply(
        &mut app,
        *id,
        probed(LocalModelListStatus::AuthenticationFailed, &[]),
    );
    assert!(matches!(
        app.setup.detect,
        Detect::Found {
            state: FoundState::NeedsKey(crate::setup::KeyCheck::Refused(_)),
            ..
        }
    ));
}

#[test]
fn choosing_a_service_does_not_need_a_found_server() {
    let (mut app, _) = demo();
    drop(app.update(Message::Setup(SetupMsg::UseService(
        client_state::view::ProviderKind::OpenRouter,
    ))));
    assert_eq!(
        app.setup.source,
        Source::Service(client_state::view::ProviderKind::OpenRouter)
    );
    app.setup.profile().unwrap_err();
    let _ = Owner::Setup;
    let _ = Replayed::No;
}
