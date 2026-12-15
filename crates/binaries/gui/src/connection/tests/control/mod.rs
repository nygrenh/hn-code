//! Local master control: start, stop, restart, and the unreachable-start offer.
use crate::prelude::*;

use crate::connection::{Busy, LocalAction, LocalState, Locality};

use super::*;

fn running() -> LocalState {
    LocalState::Running {
        address: "127.0.0.1:7000".into(),
        version: "0.1.0".into(),
    }
}

/// A local master entry in `phase`, with a known data directory.
fn local_app(phase: MasterPhase) -> App {
    let (mut app, _) = app_with(Some(phase));
    app.connection.masters[0].endpoints = vec![String::from("ws://127.0.0.1:7000")];
    app.connection.local_data_dir = Some("/data".into());
    app
}

fn done(app: &mut App, action: Option<LocalAction>, result: Result<LocalState, Arc<Error>>) {
    send(app, ConnMsg::LocalDone(action, result));
}

#[test]
fn only_loopback_masters_with_a_known_data_dir_are_local() {
    let mut app = local_app(MasterPhase::Ready);
    assert!(app.connection.is_local(&app.connection.masters[0]));
    app.connection.masters[0].endpoints = vec![String::from("wss://host:7000")];
    assert!(!app.connection.is_local(&app.connection.masters[0]));
    app.connection.masters[0].endpoints = vec![String::from("ws://localhost:1")];
    app.connection.local_data_dir = None;
    assert!(!app.connection.is_local(&app.connection.masters[0]));
}

#[test]
fn selecting_a_local_master_checks_its_status() {
    let mut app = local_app(MasterPhase::Ready);
    send(&mut app, ConnMsg::Show(master()));
    assert_eq!(app.connection.local.busy, Some(Busy::Checking));
    done(&mut app, None, Ok(running()));
    assert_eq!(app.connection.local.state, running());
    assert!(app.connection.local.busy.is_none());
}

#[test]
fn a_remote_master_is_never_probed() {
    let (mut app, _) = app_with(Some(MasterPhase::Ready));
    app.connection.local_data_dir = Some("/data".into());
    send(&mut app, ConnMsg::Show(master()));
    assert!(app.connection.local.busy.is_none());
}

#[test]
fn start_shows_progress_then_the_running_state() {
    let mut app = local_app(MasterPhase::Disconnected);
    send(&mut app, ConnMsg::LocalDo(master(), LocalAction::Start));
    assert_eq!(
        app.connection.local.busy,
        Some(Busy::Doing(LocalAction::Start))
    );
    assert!(status(&app).contains("Starting"));
    done(&mut app, Some(LocalAction::Start), Ok(running()));
    assert!(app.connection.local.busy.is_none());
    assert_eq!(app.connection.local.state, running());
    assert_eq!(
        app.connection.status.as_ref().unwrap().severity(),
        crate::app::Severity::Info
    );
}

#[test]
fn a_second_action_is_ignored_while_one_runs() {
    let mut app = local_app(MasterPhase::Ready);
    send(&mut app, ConnMsg::LocalDo(master(), LocalAction::Stop));
    send(&mut app, ConnMsg::LocalDo(master(), LocalAction::Restart));
    assert_eq!(
        app.connection.local.busy,
        Some(Busy::Doing(LocalAction::Stop))
    );
}

#[test]
fn stop_and_restart_report_their_outcome() {
    let mut app = local_app(MasterPhase::Ready);
    send(&mut app, ConnMsg::LocalDo(master(), LocalAction::Stop));
    done(&mut app, Some(LocalAction::Stop), Ok(LocalState::Stopped));
    assert_eq!(app.connection.local.state, LocalState::Stopped);
    assert!(status(&app).contains("stopped"));
    send(&mut app, ConnMsg::LocalDo(master(), LocalAction::Restart));
    done(&mut app, Some(LocalAction::Restart), Ok(running()));
    assert_eq!(app.connection.local.state, running());
    assert!(status(&app).contains("restarted"));
}

#[test]
fn failures_show_plain_text_and_allow_a_retry() {
    for action in [LocalAction::Start, LocalAction::Stop, LocalAction::Restart] {
        let mut app = local_app(MasterPhase::Ready);
        send(&mut app, ConnMsg::LocalDo(master(), action));
        done(
            &mut app,
            Some(action),
            Err(failure("port 7000 is already in use")),
        );
        assert_eq!(
            app.connection.status.as_ref().unwrap().severity(),
            crate::app::Severity::Error
        );
        assert!(status(&app).contains("port 7000 is already in use"));
        assert_eq!(app.connection.local.state, LocalState::Unknown);
        // The state is re-read after a failure.
        assert_eq!(app.connection.local.busy, Some(Busy::Checking));
        done(&mut app, None, Ok(LocalState::Stopped));
        assert_eq!(app.connection.local.state, LocalState::Stopped);
        send(&mut app, ConnMsg::LocalDo(master(), action));
        assert_eq!(app.connection.local.busy, Some(Busy::Doing(action)));
    }
}

#[test]
fn a_failed_status_check_leaves_the_state_unknown() {
    let mut app = local_app(MasterPhase::Ready);
    app.connection.local.state = running();
    send(&mut app, ConnMsg::LocalRefresh(master()));
    done(&mut app, None, Err(failure("timed out")));
    assert_eq!(app.connection.local.state, LocalState::Unknown);
}

#[test]
fn a_stray_result_changes_nothing() {
    let mut app = local_app(MasterPhase::Ready);
    done(&mut app, Some(LocalAction::Start), Ok(running()));
    assert_eq!(app.connection.local.state, LocalState::Unknown);
}

#[test]
fn an_unreachable_stopped_local_master_offers_start() {
    let mut app = local_app(MasterPhase::Disconnected);
    let c = &app.connection;
    assert!(c.local.offers_start(c, &c.masters[0]));
    app.connection.local.state = running();
    let c = &app.connection;
    assert!(!c.local.offers_start(c, &c.masters[0]));
}

#[test]
fn no_offer_for_a_ready_remote_or_busy_master() {
    let mut app = local_app(MasterPhase::Ready);
    let c = &app.connection;
    assert!(!c.local.offers_start(c, &c.masters[0]));
    app.connection.masters[0].phase = MasterPhase::Disconnected;
    app.connection.local.busy = Some(Busy::Checking);
    let c = &app.connection;
    assert!(!c.local.offers_start(c, &c.masters[0]));
    app.connection.local.busy = None;
    app.connection.masters[0].endpoints = vec![String::from("wss://host:7000")];
    let c = &app.connection;
    assert!(!c.local.offers_start(c, &c.masters[0]));
}

#[test]
fn without_a_data_dir_start_fails_with_a_message() {
    let mut app = local_app(MasterPhase::Disconnected);
    app.connection.local_data_dir = None;
    send(&mut app, ConnMsg::LocalDo(master(), LocalAction::Start));
    assert!(app.connection.local.busy.is_none());
    assert_eq!(
        app.connection.status.as_ref().unwrap().severity(),
        crate::app::Severity::Error
    );
}

#[test]
fn the_pane_renders_for_each_local_state() {
    let mut app = local_app(MasterPhase::Disconnected);
    app.layers.set_masters(true);
    send(&mut app, ConnMsg::Select(master()));
    for state in [LocalState::Unknown, LocalState::Stopped, running()] {
        app.connection.local.state = state;
        drop(app.view());
    }
}

#[test]
fn locality_follows_the_bound_port() {
    let mut app = local_app(MasterPhase::Ready);
    let loc = |app: &App| {
        app.connection
            .local
            .locality(&app.connection, &app.connection.masters[0])
    };
    assert_eq!(loc(&app), Locality::Maybe);
    app.connection.local.state = LocalState::Stopped;
    assert_eq!(loc(&app), Locality::Maybe);
    app.connection.local.state = running();
    assert_eq!(loc(&app), Locality::This);
    app.connection.local.state = LocalState::Running {
        address: "127.0.0.1:7001".into(),
        version: "0.1.0".into(),
    };
    assert_eq!(loc(&app), Locality::Other);
    app.connection.masters[0].endpoints = vec![String::from("wss://host:7000")];
    assert_eq!(loc(&app), Locality::Remote);
    drop(app.view());
}

#[test]
fn a_different_running_master_gets_no_start_offer() {
    let mut app = local_app(MasterPhase::Disconnected);
    app.connection.local.state = LocalState::Running {
        address: "127.0.0.1:7001".into(),
        version: "0.1.0".into(),
    };
    app.layers.set_masters(true);
    send(&mut app, ConnMsg::Select(master()));
    let c = &app.connection;
    assert!(!c.local.offers_start(c, &c.masters[0]));
    drop(app.view());
}

#[test]
fn launch_wants_a_local_master_unless_only_remote_ones_exist() {
    let mut app = local_app(MasterPhase::Disconnected);
    assert!(app.connection.wants_local_master());
    app.connection.masters[0].endpoints = vec![String::from("wss://host:7000")];
    assert!(!app.connection.wants_local_master());
    app.connection.masters.clear();
    assert!(app.connection.wants_local_master());
}

#[test]
fn a_started_master_reconnects_the_local_entry_that_was_waiting() {
    let (mut app, recorder) = {
        let (mut app, recorder) = app_with(Some(MasterPhase::Backoff {
            until: std::time::Instant::now(),
        }));
        app.connection.masters[0].endpoints = vec![String::from("ws://127.0.0.1:7000")];
        app.connection.local_data_dir = Some("/data".into());
        (app, recorder)
    };
    app.connection.local.busy = Some(Busy::Checking);
    send(&mut app, ConnMsg::Autostarted(Ok(running())));
    assert!(app.connection.local.busy.is_none());
    assert_eq!(app.connection.local.state, running());
    assert!(matches!(
        recorder.take().as_slice(),
        [Intent::Connect(id)] if *id == master()
    ));
}

#[test]
fn a_restarted_master_clears_a_version_mismatch_before_connecting() {
    let (mut app, recorder) = app_with(Some(MasterPhase::VersionMismatch {
        min: Some(0),
        max: Some(0),
    }));
    app.connection.masters[0].endpoints = vec![String::from("ws://127.0.0.1:7000")];
    app.connection.local_data_dir = Some("/data".into());
    send(&mut app, ConnMsg::Autostarted(Ok(running())));
    assert!(matches!(
        recorder.take().as_slice(),
        [Intent::Disconnect(a), Intent::Connect(b)] if *a == master() && *b == master()
    ));
}

#[test]
fn a_failed_or_stopped_autostart_connects_nothing_and_says_why() {
    let (mut app, recorder) = app_with(Some(MasterPhase::Disconnected));
    app.connection.masters[0].endpoints = vec![String::from("ws://127.0.0.1:7000")];
    app.connection.local_data_dir = Some("/data".into());
    send(&mut app, ConnMsg::Autostarted(Ok(LocalState::Stopped)));
    assert!(recorder.take().is_empty());
    send(
        &mut app,
        ConnMsg::Autostarted(Err(failure("port 7000 is already in use"))),
    );
    assert!(recorder.take().is_empty());
    assert_eq!(app.connection.local.state, LocalState::Unknown);
    assert!(status(&app).contains("port 7000 is already in use"));
}

#[test]
fn version_advice_depends_on_the_older_side_and_where_the_master_runs() {
    use client_present::NextStep;
    let entry = |min, max| {
        let mut entry = super::entry(MasterPhase::VersionMismatch { min, max });
        entry.endpoints = vec![String::from("ws://127.0.0.1:7000")];
        entry
    };
    let next = |entry: &MasterEntry, local| entry.version_advice(local).unwrap().next;
    let older_master = entry(Some(0), Some(0));
    assert_eq!(
        next(&older_master, true),
        Some(NextStep::RestartMaster {
            master: Some(master())
        })
    );
    assert_eq!(next(&older_master, false), Some(NextStep::UpdateMaster));
    let newer_master = entry(Some(u16::MAX), Some(u16::MAX));
    assert_eq!(next(&newer_master, true), Some(NextStep::UpdateApp));
    assert!(older_master.reconnectable());
    assert!(
        super::entry(MasterPhase::Ready)
            .version_advice(true)
            .is_none()
    );
}
