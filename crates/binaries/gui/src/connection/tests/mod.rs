//! Masters pane without a display: messages drive `update`, a recording sink
//! stands in for the runtime.
#![expect(
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]
use crate::prelude::*;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use client_runtime::MemoryRegistry;
use client_runtime::re_exports::{ClientRegistry, MasterId, MasterState, RegistryRecord};
use client_runtime::{Invite, MasterKey};
use client_state::re_exports::{DeviceId, InviteId, Timestamp};
use client_state::view::{
    ClientEvent, DeviceInfoView, DeviceKind, DeviceView, Intent, IntentFailure, IntentId,
    IntentReply, IntentStatus, InviteInfoView, MasterPhase, Mutation, PreconditionView,
    ReadRequest, Replayed, RpcCode, RpcFailure, RpcFailureDetail,
};

use crate::app::{App, Message};
use crate::live::IntentSink;
use crate::model::Model;
use crate::persist::UiState;

use crate::wizard::Nav;

use super::{ConnMsg, ConnectMode, DeviceMsg, MasterEntry, NewInvite, SecretText, invite, store};

mod control;
mod manage;
mod pairing;
mod setup;
mod text;

const KEY: [u8; 32] = [0x11; 32];
const CODE_HEX: &str = "00112233445566778899aabbccddeeff";
const LINK: &str = "hn-code://pair?key=11&code=00112233445566778899aabbccddeeff";

/// Records intents under ids 1, 2, 3, … across `take` calls.
#[derive(Debug, Default)]
struct Recorder {
    intents: Mutex<Vec<Intent>>,
    next: AtomicU64,
}

impl IntentSink for Recorder {
    fn submit(&self, intent: Intent) -> Result<IntentId, Error> {
        let mut intents = self.intents.lock().unwrap_or_else(PoisonError::into_inner);
        intents.push(intent);
        Ok(IntentId::new(self.next.fetch_add(1, Ordering::Relaxed) + 1))
    }
}

impl Recorder {
    fn take(&self) -> Vec<Intent> {
        std::mem::take(&mut *self.intents.lock().unwrap())
    }
}

fn master() -> MasterId {
    MasterKey::from_bytes(KEY).master_id()
}

fn own_device() -> DeviceId {
    DeviceId::from_bytes([0x22; 32])
}

fn other_device() -> DeviceId {
    DeviceId::from_bytes([0x33; 32])
}

fn invite_id() -> InviteId {
    InviteId::from_bytes([0x44; 16])
}

fn at() -> Timestamp {
    "2026-11-22T10:00:00.000Z".parse().unwrap()
}

fn uri() -> String {
    format!(
        "hn-code://pair?key={}&invite={}&code={CODE_HEX}&endpoint=wss%3A%2F%2Fhost%3A7000&label=Home",
        "11".repeat(32),
        invite_id()
    )
}

fn secret(text: &str) -> SecretText {
    SecretText::new(text.to_owned())
}

fn entry(phase: MasterPhase) -> MasterEntry {
    MasterEntry {
        id: master(),
        label: String::from("Home"),
        endpoints: vec![String::from("wss://host:7000")],
        auto_connect: true,
        state: MasterState::Active,
        last_ready: Some(at()),
        phase,
        device: Some(DeviceView {
            id: own_device(),
            name: String::from("laptop"),
        }),
    }
}

fn device(id: DeviceId, this_device: bool) -> DeviceInfoView {
    DeviceInfoView {
        id,
        name: String::from(if this_device { "laptop" } else { "phone" }),
        kind: DeviceKind::Gui,
        paired_at: at(),
        paired_via: None,
        last_seen: at(),
        revoked_at: None,
        revoked_by: None,
        this_device,
    }
}

fn precondition(view: PreconditionView) -> IntentFailure {
    IntentFailure::Conflict(RpcFailure {
        code: RpcCode::PreconditionFailed,
        message: String::from("precondition failed"),
        retry_after_ms: None,
        detail: RpcFailureDetail::Precondition(view),
    })
}

/// A live-looking shell whose master is `phase`, its intents going to the recorder.
fn app_with(phase: Option<MasterPhase>) -> (App, Arc<Recorder>) {
    let recorder = Arc::new(Recorder::default());
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    app.sink = Some(Arc::clone(&recorder) as Arc<dyn IntentSink>);
    if let Some(phase) = phase {
        app.connection.masters = vec![entry(phase)];
    }
    (app, recorder)
}

fn send(app: &mut App, m: ConnMsg) {
    drop(app.update(Message::Connection(m)));
}

/// Pastes nothing; presses Connect for a link already typed.
fn submit(app: &mut App) {
    assert!(
        app.layers.add_draft().is_some(),
        "open a connection form before submitting"
    );
    app.layers.add_draft_mut().unwrap().values_mut().mode = ConnectMode::Remote;
    send(app, ConnMsg::ConnectGo);
}

fn dev(app: &mut App, m: DeviceMsg) {
    send(app, ConnMsg::Device(m));
}

fn event(app: &mut App, e: ClientEvent) {
    drop(app.update(Message::Client(e)));
}

fn finish(app: &mut App, id: u64, status: IntentStatus) {
    if let IntentStatus::Completed(reply @ (IntentReply::Devices(_) | IntentReply::Invites(_))) =
        status
    {
        let query = match reply {
            IntentReply::Devices(_) => ReadRequest::ListDevices(master()),
            IntentReply::Invites(_) => ReadRequest::ListInvites(master()),
            _ => panic!("expected device resource reply"),
        };
        Arc::make_mut(&mut app.model).set_read(query, Ok(reply));
        app.connection_snapshot();
        return;
    }
    event(
        app,
        ClientEvent::Intent {
            id: IntentId::new(id),
            status,
            action: None,
        },
    );
}

fn finish_action(app: &mut App, id: u64, mutation: &Mutation, status: IntentStatus) {
    use client_state::view::{IntentAction, Target};
    let action = Some(Arc::new(IntentAction {
        target: Target::of(mutation),
        kind: mutation.kind(),
    }));
    event(
        app,
        ClientEvent::Intent {
            id: IntentId::new(id),
            status,
            action,
        },
    );
}

fn status(app: &App) -> String {
    app.connection
        .status
        .as_ref()
        .map_or_else(String::new, |status| {
            let wording = status.wording();
            match wording.detail {
                Some(detail) => crate::errors::with_reason(&wording.headline, &detail),
                None => wording.headline.into_owned(),
            }
        })
}

fn failure(text: &str) -> Arc<Error> {
    Arc::new(gui_err!(LocalState, text.to_owned()))
}

/// The selected, ready master with its list requests answered.
fn selected(devices: Vec<DeviceInfoView>) -> (App, Arc<Recorder>) {
    let (mut app, recorder) = app_with(Some(MasterPhase::Ready));
    send(&mut app, ConnMsg::Show(master()));
    finish(
        &mut app,
        1,
        IntentStatus::Completed(IntentReply::Devices(devices)),
    );
    finish(
        &mut app,
        2,
        IntentStatus::Completed(IntentReply::Invites(vec![])),
    );
    recorder.take();
    (app, recorder)
}
