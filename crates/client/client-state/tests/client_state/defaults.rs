//! Saved session defaults: read, replace as a whole, and an unknown master.

use hn_code_client_state::view::{
    Intent, IntentFailure, IntentReply, IntentStatus, Mode, Permission, ReadRequest,
    SessionDefaults,
};
use protocol::{ClientBody, ServerBody, SessionDefaultsInfo, SessionDefaultsW};

use crate::common::{Harness, master, statuses};
use crate::fixtures::request;

fn wire(defaults: &SessionDefaults) -> SessionDefaultsW {
    SessionDefaultsW {
        mode: protocol::Mode::new(defaults.mode.code()),
        default_profile: defaults.default_profile,
        edit: protocol::Permission::new(defaults.edit.code()),
        run_commands: protocol::Permission::new(defaults.run_commands.code()),
    }
}

fn wanted() -> SessionDefaults {
    SessionDefaults {
        mode: Mode::Plan,
        default_profile: None,
        edit: Permission::Ask,
        run_commands: Permission::Allow,
    }
}

#[test]
fn a_read_answers_with_the_masters_defaults() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::GetSessionDefaults(master())));
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::GetSessionDefaults(_))
    });
    let effects = harness.reply(
        corr,
        ServerBody::SessionDefaultsInfo(SessionDefaultsInfo {
            defaults: wire(&wanted()),
        }),
    );
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(IntentReply::SessionDefaults(found))] if *found == wanted()
    ));
}

#[test]
fn a_replace_sends_every_field_in_one_request() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::SetSessionDefaults {
        master: master(),
        defaults: wanted(),
    });
    let (corr, body) = request(&effects, |body| {
        matches!(body, ClientBody::SetSessionDefaults(_))
    });
    let ClientBody::SetSessionDefaults(sent) = body else {
        panic!("not a set");
    };
    assert_eq!(sent.defaults, wire(&wanted()));
    let effects = harness.reply(
        corr,
        ServerBody::SessionDefaultsInfo(SessionDefaultsInfo {
            defaults: sent.defaults,
        }),
    );
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(IntentReply::SessionDefaults(found))] if *found == wanted()
    ));
}

#[test]
fn a_replace_for_an_unknown_master_fails_and_queues_nothing() {
    let mut harness = Harness::new();
    let (id, effects) = harness.intent(Intent::SetSessionDefaults {
        master: master(),
        defaults: wanted(),
    });
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Failed(IntentFailure::UnknownMaster)]
    ));
    assert!(harness.state.outbox(master()).is_empty());
}
