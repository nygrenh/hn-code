//! The form of a model server, against a recording sink.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ServerAddress};
use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentReply, IntentStatus, ModelServerSettings,
    ModelServerView, QueueOrder, ReadRequest,
};

use super::{Recorder, demo, read_reply, reply};
use crate::app::{App, Message};
use crate::model_servers::ServerMsg;
use crate::profiles::ProfilesMsg;

pub(in crate::tests) fn server() -> ModelServerView {
    ModelServerView {
        address: ServerAddress::of_url("http://localhost:8080").expect("address"),
        settings: ModelServerSettings {
            requests_at_once: Some(1),
            order: QueueOrder::ToEnd,
            first_token_secs: 1_800,
        },
    }
}

fn edit(app: &mut App, message: ServerMsg) {
    drop(app.update(Message::ModelServer(message)));
}

/// The form of the only server, open over the profile list.
fn opened() -> (App, std::sync::Arc<Recorder>, MasterId) {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    read_reply(
        &mut app,
        ReadRequest::ListProfiles(master),
        Ok(IntentReply::Profiles {
            profiles: Vec::new(),
            title_profile: None,
            servers: vec![server()],
        }),
    );
    drop(app.update(Message::Profiles(ProfilesMsg::Open)));
    let list = app.layers.focus_key().expect("profile list");
    edit(&mut app, ServerMsg::Open(list, master, server().address));
    assert!(app.layers.model_server_mut().is_some());
    drop(recorder.take());
    (app, recorder, master)
}

#[test]
fn a_save_sends_every_setting_closes_the_form_and_reads_again() {
    let (mut app, recorder, master) = opened();
    edit(&mut app, ServerMsg::Requests(" 2 ".into()));
    edit(&mut app, ServerMsg::Order(QueueOrder::TakeTurns));
    edit(&mut app, ServerMsg::FirstToken("90".into()));
    edit(&mut app, ServerMsg::Save);
    let sent = recorder.take();
    let [(id, Intent::SetModelServer { server: saved, .. })] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    let wanted = ModelServerSettings {
        requests_at_once: Some(2),
        order: QueueOrder::TakeTurns,
        first_token_secs: 90,
    };
    assert_eq!(saved.settings, wanted);
    // One save at a time.
    edit(&mut app, ServerMsg::Save);
    assert!(recorder.take().is_empty());
    reply(&mut app, *id, IntentReply::ModelServer(saved.clone()));
    assert!(app.layers.model_server_mut().is_none());
    assert!(app.layers.profiles().is_some());
    assert!(recorder.intents().iter().any(
        |sent| matches!(sent, Intent::Read(ReadRequest::ListProfiles(from)) if *from == master)
    ));
}

#[test]
fn an_empty_limit_means_no_limit() {
    let (mut app, recorder, _) = opened();
    edit(&mut app, ServerMsg::Requests(String::new()));
    edit(&mut app, ServerMsg::Save);
    assert!(matches!(
        recorder.take().as_slice(),
        [(_, Intent::SetModelServer { server, .. })] if server.settings.requests_at_once.is_none()
    ));
}

#[test]
fn a_bad_number_is_refused_before_sending() {
    for message in [
        ServerMsg::Requests("0".into()),
        ServerMsg::Requests("70000".into()),
        ServerMsg::FirstToken(String::new()),
        ServerMsg::FirstToken("soon".into()),
    ] {
        let (mut app, recorder, _) = opened();
        edit(&mut app, message);
        edit(&mut app, ServerMsg::Save);
        assert!(recorder.take().is_empty());
        assert!(
            app.layers
                .model_server_mut()
                .is_some_and(|form| form.checked)
        );
    }
}

#[test]
fn a_failed_save_keeps_what_was_typed() {
    let (mut app, recorder, _) = opened();
    edit(&mut app, ServerMsg::Requests("4".into()));
    edit(&mut app, ServerMsg::Save);
    let id = recorder.take()[0].0;
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status: IntentStatus::Failed(IntentFailure::Timeout),
        action: None,
    })));
    let form = app.layers.model_server_mut().expect("form");
    assert_eq!(form.values.requests, "4");
    assert!(form.failure.is_some() && !form.busy() && form.dirty());
}
