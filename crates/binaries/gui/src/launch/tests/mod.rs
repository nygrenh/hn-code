//! The launch steps, their order, keys and failures.
#![expect(unused_imports, reason = "convention prelude import")]
#![expect(
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]
use crate::prelude::*;

use client_present::LaunchStep;
use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{
    ContextWindow, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, Mode, Mutation,
    ProfileParams, ProfileView, ProviderKind, ProviderView, Replayed, SessionDefaults,
    WindowSource,
};

use crate::connection::SecretText;

use super::{Launch, Model, NewProfile, Progress, Project, Spec};

const KEY: &str = "sk-test-secret";

fn profile() -> NewProfile {
    NewProfile {
        name: "Ollama".into(),
        kind: ProviderKind::OpenAi,
        model: "qwen".into(),
        base_url: Some("http://127.0.0.1:11434/v1".into()),
        context: Some(ContextWindow {
            tokens: 32768,
            source: WindowSource::Server,
        }),
        secret: SecretText::new(KEY.into()),
    }
}

fn folder() -> Project {
    Project::Folder {
        name: "web".into(),
        path: "/work/web".into(),
    }
}

fn reply(launch: &mut Launch, id: u64, reply: IntentReply) -> Progress {
    launch.apply(IntentId::new(id), &IntentStatus::Completed(reply))
}

fn ask(launch: &mut Launch, id: u64) -> Intent {
    let intent = launch.intent().unwrap();
    launch.asked = Some(IntentId::new(id));
    intent
}

fn defaults() -> SessionDefaults {
    SessionDefaults {
        mode: Mode::Agent,
        default_profile: None,
        edit: client_state::view::Permission::Ask,
        run_commands: client_state::view::Permission::Ask,
    }
}

#[test]
fn a_new_user_launch_runs_profile_project_defaults_session_in_order() {
    let model = crate::demo::model().unwrap();
    let master = model.list.projects[0].id.master();
    let mut launch = Launch::new(
        master,
        Spec {
            profile: Some(profile()),
            project: folder(),
            model: Model::Saved,
        },
    );
    assert_eq!(launch.step(), Some(LaunchStep::Profile));
    let Intent::MutateKeyed {
        mutation: Mutation::AddProfile { secret, params, .. },
        ..
    } = ask(&mut launch, 1)
    else {
        panic!("profile first");
    };
    assert!(secret.is_some(), "the key travels with the profile");
    assert_eq!(
        params.context_window,
        Some(ContextWindow {
            tokens: 32768,
            source: WindowSource::Server
        })
    );
    let created = ProfileView {
        id: client_state::view::Q::new(master, ProfileId::from_bytes([3; 16])),
        name: "Ollama".into(),
        model: "qwen".into(),
        provider: ProviderView::OpenAi,
        base_url: None,
        server: client_state::re_exports::ServerAddress::of_url("http://localhost:1")
            .expect("server"),
        params: ProfileParams::default(),
        has_secret: true,
        revision: 1,
    };
    assert_eq!(
        reply(&mut launch, 1, IntentReply::Profile(created, Replayed::No)),
        Progress::Next
    );
    let Intent::MutateKeyed {
        mutation: Mutation::RegisterProject { repo_path, .. },
        ..
    } = ask(&mut launch, 2)
    else {
        panic!("project second");
    };
    assert_eq!(repo_path, "/work/web");
    let project = model.list.projects[0].clone();
    reply(&mut launch, 2, IntentReply::Project(project, Replayed::No));
    assert!(matches!(
        ask(&mut launch, 3),
        Intent::Read(client_state::view::ReadRequest::GetSessionDefaults(_))
    ));
    assert_eq!(
        reply(&mut launch, 3, IntentReply::SessionDefaults(defaults())),
        Progress::Next
    );
    let Intent::SetSessionDefaults {
        defaults: saved, ..
    } = ask(&mut launch, 4)
    else {
        panic!("defaults saved with the new model");
    };
    assert_eq!(saved.default_profile, Some(ProfileId::from_bytes([3; 16])));
    assert_eq!(saved.mode, Mode::Agent);
    reply(&mut launch, 4, IntentReply::SessionDefaults(saved));
    let Intent::MutateKeyed {
        mutation: Mutation::CreateSession { policy, .. },
        ..
    } = ask(&mut launch, 5)
    else {
        panic!("session last");
    };
    assert!(policy.is_none(), "the master applies the saved defaults");
    let row = model.list.sessions[0].clone();
    assert!(matches!(
        reply(&mut launch, 5, IntentReply::Session(row, Replayed::No)),
        Progress::Done(_)
    ));
}

#[test]
fn a_retry_reuses_the_key_and_a_new_step_gets_a_new_one() {
    let master = MasterId::from_bytes([1; 32]);
    let mut launch = Launch::new(
        master,
        Spec {
            profile: Some(profile()),
            project: folder(),
            model: Model::Saved,
        },
    );
    let key = |intent: Intent| match intent {
        Intent::MutateKeyed { key, .. } => key,
        other => panic!("{other:?}"),
    };
    let first = key(ask(&mut launch, 1));
    let failed = launch.apply(
        IntentId::new(1),
        &IntentStatus::Failed(IntentFailure::Timeout),
    );
    assert_eq!(failed, Progress::Failed);
    assert!(!launch.busy() && launch.failure.is_some());
    assert_eq!(key(ask(&mut launch, 2)), first);
}

#[test]
fn a_known_project_needs_one_step_and_a_chosen_model_is_sent_for_that_session_only() {
    let model = crate::demo::model().unwrap();
    let project = model.list.projects[0].id;
    let profile = ProfileId::from_bytes([9; 16]);
    let mut launch = Launch::new(
        project.master(),
        Spec {
            profile: None,
            project: Project::Known(project),
            model: Model::Profile(profile),
        },
    );
    assert_eq!(launch.step(), Some(LaunchStep::Session));
    let Intent::MutateKeyed {
        mutation: Mutation::CreateSession { policy, .. },
        ..
    } = ask(&mut launch, 1)
    else {
        panic!("session only");
    };
    assert_eq!(policy.unwrap().default_profile, Some(profile));
}

#[test]
fn an_unexpected_reply_fails_the_step_and_nothing_leaks_the_key() {
    let master = MasterId::from_bytes([1; 32]);
    let mut launch = Launch::new(
        master,
        Spec {
            profile: Some(profile()),
            project: folder(),
            model: Model::Saved,
        },
    );
    drop(ask(&mut launch, 1));
    assert_eq!(
        reply(&mut launch, 1, IntentReply::SessionDefaults(defaults())),
        Progress::Failed
    );
    assert_eq!(launch.failure, Some(IntentFailure::MalformedResponse));
    assert!(!format!("{launch:?}").contains(KEY));
    assert_eq!(
        launch.apply(IntentId::new(9), &IntentStatus::Queued),
        Progress::Waiting
    );
}
