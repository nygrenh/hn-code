//! The scripted mode against the fake master.
use crate::prelude::*;

use zeroize::Zeroizing;

use super::{FakeOps, facts, local_master, profile_row, project_row, repo, session_row};
use crate::args::ProviderArg;
use crate::commands::setup::headless::{Request, run_with};

fn request(path: &str) -> Request {
    Request {
        local_master: true,
        device_name: Some("ci".to_owned()),
        provider: Some(ProviderArg::OpenRouter),
        model: Some("vendor/model".to_owned()),
        key: Some(Zeroizing::new("sk-ci".to_owned())),
        project_path: Some(path.to_owned()),
        session_title: Some("first".to_owned()),
        ..Request::default()
    }
}

#[tokio::test]
async fn a_fresh_machine_gets_everything_and_the_report_names_it() {
    let dir = repo();
    let path = dir.path().to_str().unwrap().to_owned();
    let (mut ops, log) = FakeOps::new(facts());
    let report = run_with(&mut ops, request(&path), &[]).await.unwrap();
    let log = log.lock().unwrap().clone();
    assert_eq!(log[0], "start_local invite=true");
    assert_eq!(log[1], "pair ci");
    assert!(
        log.iter()
            .any(|line| line == "add_profile model vendor/model key=sk-ci context=None")
    );
    assert!(report.profile.as_ref().unwrap().created);
    assert!(report.project.as_ref().unwrap().created);
    assert!(report.session.as_ref().unwrap().created);
    let json = report.json();
    assert_eq!(json["session"]["name"], "first");
    assert!(report.lines().iter().all(|line| !line.contains("sk-ci")));
}

#[tokio::test]
async fn a_rerun_reuses_what_exists_and_sends_no_change() {
    let dir = repo();
    let path = dir
        .path()
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let mut set = facts();
    set.profiles
        .push(crate::commands::setup::facts::ProfileRow {
            name: "model".to_owned(),
            ..profile_row()
        });
    set.projects.push(project_row(&path));
    set.sessions.push(session_row());
    set.device_name = "ci".to_owned();
    let (mut ops, log) = FakeOps::new(set);
    let mut again = request(&path);
    again.local_master = false;
    let report = run_with(&mut ops, again, &[local_master(false)])
        .await
        .unwrap();
    assert_eq!(*log.lock().unwrap(), ["open"]);
    assert!(!report.profile.as_ref().unwrap().created);
    assert!(!report.project.as_ref().unwrap().created);
    assert!(!report.session.as_ref().unwrap().created);
}

#[tokio::test]
async fn a_stopped_local_server_is_started_without_a_new_invite() {
    let (mut ops, log) = FakeOps::new(facts());
    let request = Request {
        local_master: true,
        ..Request::default()
    };
    run_with(&mut ops, request, &[local_master(true)])
        .await
        .unwrap();
    assert_eq!(*log.lock().unwrap(), ["start_local invite=false", "open"]);
}

#[tokio::test]
async fn flags_that_do_not_add_up_fail_before_anything_changes() {
    let (mut ops, log) = FakeOps::new(facts());
    let no_server = run_with(&mut ops, Request::default(), &[])
        .await
        .unwrap_err();
    assert_eq!(no_server.kind(), ErrorKind::Usage);
    assert!(no_server.message().contains("--local-master"));

    let keyless = Request {
        local_master: true,
        model: Some("m".to_owned()),
        ..Request::default()
    };
    let error = run_with(&mut ops, keyless, &[local_master(false)])
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Usage);
    assert!(error.message().contains("API key"));
    assert!(
        !log.lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("add_profile"))
    );

    let routed = Request {
        model: Some("m".to_owned()),
        no_key: true,
        provider: Some(ProviderArg::OpenAi),
        fallbacks: vec!["x".to_owned()],
        ..Request::default()
    };
    let error = run_with(&mut ops, routed, &[local_master(false)])
        .await
        .unwrap_err();
    assert!(error.message().contains("OpenRouter"));
}

#[tokio::test]
async fn local_setup_auto_selects_one_discovered_model_and_opts_in_to_context() {
    let (mut ops, log) = FakeOps::new(facts());
    let request = Request {
        local_master: true,
        provider: Some(ProviderArg::Local),
        key: Some(Zeroizing::new("local-key".to_owned())),
        use_reported_context: true,
        ..Request::default()
    };
    run_with(&mut ops, request, &[]).await.unwrap();
    let log = log.lock().unwrap();
    assert!(
        log.iter()
            .any(|line| { line == "probe_local http://127.0.0.1:30000/v1 key=true" })
    );
    assert!(log.iter().any(|line| {
        line == "add_profile test-model local/test-model key=local-key context=Some((32768, Server))"
    }));
    assert!(
        log.iter()
            .any(|line| { line == "verify_local_profile test-model local/test-model" })
    );
}

#[tokio::test]
async fn local_setup_requires_an_explicit_id_when_discovery_lists_multiple_models() {
    let (mut ops, log) = FakeOps::new(facts());
    ops.local_models.push(client_state::view::LocalModelView {
        id: "local/another".to_owned(),
        context_window_tokens: None,
    });
    let request = Request {
        local_master: true,
        provider: Some(ProviderArg::Local),
        no_key: true,
        ..Request::default()
    };
    let error = run_with(&mut ops, request, &[]).await.unwrap_err();
    assert!(error.message().contains("local/test-model, local/another"));
    assert!(
        log.lock()
            .unwrap()
            .iter()
            .all(|line| !line.starts_with("add_profile"))
    );
}

#[tokio::test]
async fn local_setup_rejects_an_id_absent_from_the_discovered_list() {
    let (mut ops, log) = FakeOps::new(facts());
    let request = Request {
        local_master: true,
        provider: Some(ProviderArg::Local),
        model: Some("not-listed".to_owned()),
        no_key: true,
        ..Request::default()
    };
    let error = run_with(&mut ops, request, &[]).await.unwrap_err();
    assert!(error.message().contains("not-listed was not listed"));
    assert!(
        log.lock()
            .unwrap()
            .iter()
            .all(|line| !line.starts_with("add_profile"))
    );
}

#[tokio::test]
async fn local_setup_reuses_one_saved_profile_and_checks_its_saved_key_without_prompting() {
    let mut existing = facts();
    existing.profiles.push(profile_row());
    let (mut ops, log) = FakeOps::new(existing);
    let request = Request {
        local_master: true,
        provider: Some(ProviderArg::Local),
        ..Request::default()
    };
    run_with(&mut ops, request, &[]).await.unwrap();
    let log = log.lock().unwrap();
    assert!(
        log.iter()
            .any(|line| line == "verify_local_profile main x/y")
    );
    assert!(log.iter().all(|line| !line.starts_with("probe_local")));
    assert!(log.iter().all(|line| !line.starts_with("add_profile")));
}

#[tokio::test]
async fn several_servers_need_a_choice() {
    let (mut ops, _log) = FakeOps::new(facts());
    let mut other = local_master(false);
    other.key = "other".to_owned();
    let error = run_with(&mut ops, Request::default(), &[local_master(false), other])
        .await
        .unwrap_err();
    assert!(error.message().contains("--master"));
}

#[tokio::test]
async fn an_untitled_session_and_a_named_server_read_well_in_text_and_stay_empty_in_json() {
    let dir = repo();
    let path = dir.path().to_str().unwrap().to_owned();
    let (mut ops, _log) = FakeOps::new(facts());
    let mut untitled = request(&path);
    untitled.session_title = None;
    let report = run_with(&mut ops, untitled, &[]).await.unwrap();
    let lines = report.lines();
    assert!(
        lines.contains(&"session untitled session (created)".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"server This computer (created)".to_owned()),
        "{lines:?}"
    );
    assert_eq!(report.json()["session"]["name"], "");
}
