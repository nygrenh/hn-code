//! Readiness across independent resources in the same selected master.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::IntentFailure;

use super::*;

fn current(count: usize) -> Remote<usize> {
    Remote {
        value: Some(count),
        source: RemoteSource::Live,
        fetch: Fetch::Idle,
    }
}

fn complete() -> Facts {
    Facts {
        selected: true,
        connected: true,
        device_known: true,
        profiles: current(1),
        projects: current(1),
        sessions: current(1),
    }
}

#[test]
fn each_resource_independently_requires_a_live_idle_value() {
    let unavailable = [
        Remote::default(),
        Remote {
            source: RemoteSource::Cache,
            ..current(1)
        },
        Remote {
            fetch: Fetch::InFlight,
            ..current(1)
        },
        Remote {
            fetch: Fetch::Failed(IntentFailure::Timeout),
            ..current(1)
        },
        Remote {
            source: RemoteSource::Cache,
            fetch: Fetch::InFlight,
            ..current(1)
        },
        Remote {
            source: RemoteSource::Cache,
            fetch: Fetch::Failed(IntentFailure::Timeout),
            ..current(1)
        },
    ];
    for remote in unavailable {
        for step in [Step::Model, Step::Project, Step::Session] {
            let mut facts = complete();
            match step {
                Step::Model => facts.profiles = remote.clone(),
                Step::Project => facts.projects = remote.clone(),
                Step::Session => facts.sessions = remote.clone(),
                Step::Master | Step::Device => panic!("only list resources are tested"),
            }
            assert_eq!(setup_state(&facts), None, "{step:?} {remote:?}");
            assert_ne!(facts.status(step), Status::Done);
        }
    }
    assert_eq!(setup_state(&complete()), Some(SetupState::Complete));
}

#[test]
fn a_loaded_session_list_is_required_even_with_live_positive_rows() {
    let model = crate::demo::model().unwrap();
    let rows = Remote {
        value: Some(Arc::new(model.list.clone())),
        source: RemoteSource::Live,
        fetch: Fetch::Idle,
    };
    let ready = Facts::from_resources(true, true, current(1), rows);
    assert_eq!(setup_state(&ready), Some(SetupState::Complete));

    let mut list = model.list;
    list.loaded = false;
    let unloaded = Facts::from_resources(
        true,
        true,
        current(1),
        Remote {
            value: Some(Arc::new(list)),
            source: RemoteSource::Live,
            fetch: Fetch::Idle,
        },
    );
    assert_eq!(setup_state(&unloaded), None);
    assert_eq!(unloaded.status(Step::Project), Status::Loading);
    assert_eq!(unloaded.status(Step::Session), Status::Loading);
}

#[test]
fn device_model_and_project_do_not_gate_opening_each_other() {
    let facts = Facts {
        profiles: current(0),
        projects: current(0),
        sessions: current(0),
        ..complete()
    };
    assert_eq!(setup_state(&facts), Some(SetupState::Incomplete));
    for step in [Step::Master, Step::Device, Step::Model, Step::Project] {
        assert!(facts.can_open(step), "{step:?}");
    }
    assert!(!facts.can_open(Step::Session));
    assert!(
        Facts {
            profiles: current(1),
            projects: current(1),
            ..facts
        }
        .can_open(Step::Session)
    );
}

#[test]
fn a_skipped_step_no_longer_counts_as_to_do() {
    let facts = Facts {
        profiles: current(0),
        ..complete()
    };
    assert!(unsettled(&facts, |_| false));
    assert!(!unsettled(&facts, |step| step == Step::Model));
}
