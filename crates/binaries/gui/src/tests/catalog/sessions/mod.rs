//! The new-session screen and the saved defaults screen.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::{demo, read_reply, reply};
use crate::app::Message;
use crate::defaults::DefaultsMsg;
use crate::folder_pick::Picked;
use crate::new_session::{NewSessionMsg, Where};
use client_state::view::{
    Intent, IntentFailure, IntentReply, IntentStatus, Mode, Mutation, Permission, ReadRequest,
    Replayed, SessionDefaults,
};

fn defaults() -> SessionDefaults {
    SessionDefaults {
        mode: Mode::Agent,
        default_profile: None,
        edit: Permission::Ask,
        run_commands: Permission::Ask,
    }
}

fn ns(app: &mut crate::app::App, message: NewSessionMsg) {
    drop(app.update(Message::NewSession(message)));
}

#[test]
fn the_active_project_is_preselected_and_start_sends_one_create_with_no_policy() {
    let (mut app, recorder) = demo();
    ns(&mut app, NewSessionMsg::Open);
    let screen = app.layers.new_session().unwrap();
    assert!(matches!(screen.place, Where::Project(_)));
    drop(recorder.take());
    ns(&mut app, NewSessionMsg::Start);
    let sent = recorder.take();
    assert!(matches!(
        sent.as_slice(),
        [(
            _,
            Intent::MutateKeyed {
                mutation: Mutation::CreateSession { policy: None, .. },
                ..
            }
        )]
    ));
    let row = app.model.list.sessions[0].clone();
    reply(
        &mut app,
        sent[0].0,
        IntentReply::Session(row.clone(), Replayed::No),
    );
    assert!(app.layers.new_session().is_none());
    assert_eq!(app.active, Some(row.id));
}

#[test]
fn start_without_a_project_sends_nothing() {
    let (mut app, recorder) = demo();
    ns(&mut app, NewSessionMsg::Open);
    app.layers.new_session_mut().unwrap().place = Where::None;
    drop(recorder.take());
    ns(&mut app, NewSessionMsg::Start);
    assert!(recorder.take().is_empty());
}

#[test]
fn a_new_folder_is_registered_before_the_session_is_created() {
    let (mut app, recorder) = demo();
    ns(&mut app, NewSessionMsg::Open);
    app.new_session_folder(Picked {
        path: "/work/web".into(),
        name: "web".into(),
        head: None,
    });
    drop(recorder.take());
    ns(&mut app, NewSessionMsg::Start);
    let sent = recorder.take();
    assert!(matches!(
        sent.as_slice(),
        [(_, Intent::MutateKeyed { mutation: Mutation::RegisterProject { repo_path, .. }, .. })]
            if repo_path == "/work/web"
    ));
    let project = app.model.list.projects[0].clone();
    reply(
        &mut app,
        sent[0].0,
        IntentReply::Project(project, Replayed::No),
    );
    let next = recorder.take();
    assert!(matches!(
        next.as_slice(),
        [(
            _,
            Intent::MutateKeyed {
                mutation: Mutation::CreateSession { .. },
                ..
            }
        )]
    ));
}

#[test]
fn a_failed_start_keeps_the_screen_and_a_retry_sends_the_same_step() {
    let (mut app, recorder) = demo();
    ns(&mut app, NewSessionMsg::Open);
    drop(recorder.take());
    ns(&mut app, NewSessionMsg::Start);
    let first = recorder.take();
    let status = IntentStatus::Failed(IntentFailure::Timeout);
    drop(
        app.update(Message::Client(client_state::view::ClientEvent::Intent {
            id: first[0].0,
            status,
            action: None,
        })),
    );
    let screen = app.layers.new_session().unwrap();
    assert!(screen.launch.as_ref().is_some_and(|l| l.failure.is_some()));
    ns(&mut app, NewSessionMsg::Retry);
    let again = recorder.take();
    let key = |sent: &[(client_state::view::IntentId, Intent)]| match &sent[0].1 {
        Intent::MutateKeyed { key, .. } => *key,
        other => panic!("{other:?}"),
    };
    assert_eq!(key(&first), key(&again));
}

#[test]
fn defaults_change_one_value_and_read_again_when_saved() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    read_reply(
        &mut app,
        ReadRequest::GetSessionDefaults(master),
        Ok(IntentReply::SessionDefaults(defaults())),
    );
    drop(app.update(Message::Defaults(DefaultsMsg::Open)));
    assert!(app.layers.defaults().is_some());
    drop(recorder.take());
    drop(app.update(Message::Defaults(DefaultsMsg::Edit(Permission::Allow))));
    let sent = recorder.take();
    let [
        (
            id,
            Intent::SetSessionDefaults {
                defaults: saved, ..
            },
        ),
    ] = sent.as_slice()
    else {
        panic!("{sent:?}");
    };
    assert_eq!(saved.edit, Permission::Allow);
    assert_eq!(saved.run_commands, Permission::Ask);
    assert_eq!(saved.mode, Mode::Agent);
    assert!(app.layers.defaults().unwrap().saving.is_some());
    reply(&mut app, *id, IntentReply::SessionDefaults(*saved));
    assert!(app.layers.defaults().unwrap().saving.is_none());
    assert!(matches!(
        recorder.take().as_slice(),
        [(_, Intent::Read(ReadRequest::GetSessionDefaults(_)))]
    ));
}

#[test]
fn a_failed_save_says_so_and_retry_sends_it_again() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    read_reply(
        &mut app,
        ReadRequest::GetSessionDefaults(master),
        Ok(IntentReply::SessionDefaults(defaults())),
    );
    drop(app.update(Message::Defaults(DefaultsMsg::Open)));
    drop(app.update(Message::Defaults(DefaultsMsg::Commands(Permission::Allow))));
    let sent = recorder.take();
    let id = sent.last().unwrap().0;
    drop(
        app.update(Message::Client(client_state::view::ClientEvent::Intent {
            id,
            status: IntentStatus::Failed(IntentFailure::Timeout),
            action: None,
        })),
    );
    assert!(app.layers.defaults().unwrap().failure.is_some());
    drop(app.update(Message::Defaults(DefaultsMsg::Retry)));
    assert!(matches!(
        recorder.take().last(),
        Some((_, Intent::SetSessionDefaults { defaults, .. })) if defaults.run_commands == Permission::Allow
    ));
}

#[test]
fn escape_closes_the_folder_picker_before_the_screen_under_it() {
    let (mut app, _) = demo();
    ns(&mut app, NewSessionMsg::Open);
    ns(&mut app, NewSessionMsg::Browse);
    assert!(app.layers.folder_picker().is_some());
    drop(app.update(Message::DismissLayer));
    assert!(app.layers.folder_picker().is_none());
    assert!(app.layers.new_session().is_some());
}
