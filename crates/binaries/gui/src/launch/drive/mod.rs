//! Sending launch steps and routing their replies.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{ClientEvent, IntentFailure, Q};

use crate::app::App;

use super::{Launch, Owner, Progress};

impl App {
    fn launch_slot(&mut self, owner: Owner) -> Option<&mut Option<Launch>> {
        match owner {
            Owner::Setup => Some(&mut self.setup.launch),
            Owner::NewSession => self
                .layers
                .new_session_mut()
                .map(|screen| &mut screen.launch),
            Owner::Direct => Some(&mut self.catalog.direct),
        }
    }

    /// Sends the current step of `owner`'s launch; a retry sends it again with its key.
    pub(crate) fn launch_send(&mut self, owner: Owner) {
        let Some(launch) = self.launch_slot(owner).and_then(Option::as_mut) else {
            return;
        };
        if launch.busy() {
            return;
        }
        launch.failure = None;
        let intent = launch.intent();
        let sent = match intent {
            Ok(intent) => self.submit_id(intent).ok_or(IntentFailure::NotConnected),
            Err(failure) => Err(failure),
        };
        let Some(launch) = self.launch_slot(owner).and_then(Option::as_mut) else {
            return;
        };
        match sent {
            Ok(id) => launch.asked = Some(id),
            Err(failure) => launch.failure = Some(failure),
        }
    }

    /// Routes a reply to the launch that asked; false when none did.
    pub(crate) fn launch_event(&mut self, event: &ClientEvent) -> bool {
        let ClientEvent::Intent { id, status, .. } = event else {
            return false;
        };
        for owner in [Owner::Setup, Owner::NewSession, Owner::Direct] {
            let Some(launch) = self.launch_slot(owner).and_then(Option::as_mut) else {
                continue;
            };
            if launch.asked != Some(*id) {
                continue;
            }
            let master = launch.master;
            let profile_step = launch.step() == Some(client_present::LaunchStep::Profile);
            match launch.apply(*id, status) {
                Progress::Waiting => {}
                Progress::Next => {
                    if profile_step {
                        let _ = self.refresh_offers(master);
                    }
                    self.launch_send(owner);
                }
                Progress::Failed => {
                    if owner == Owner::Direct {
                        self.launch_direct_failed();
                    }
                }
                Progress::Done(session) => self.launch_done(owner, master, session),
            }
            return true;
        }
        false
    }

    fn launch_done(
        &mut self,
        owner: Owner,
        master: client_state::re_exports::MasterId,
        session: Q<SessionId>,
    ) {
        match owner {
            Owner::Setup => {
                self.setup = crate::setup::Setup {
                    finished: true,
                    ..crate::setup::Setup::default()
                };
            }
            Owner::NewSession => self.layers.set_new_session(None),
            Owner::Direct => self.catalog.direct = None,
        }
        let _ = self.refresh_offers(master);
        self.switch_to(session);
        self.open_active();
    }

    /// A start without a screen failed: say so where the user is looking.
    fn launch_direct_failed(&mut self) {
        let Some(launch) = self.catalog.direct.take() else {
            return;
        };
        let (Some(failure), master) = (launch.failure.clone(), launch.master) else {
            return;
        };
        self.notice(
            crate::app::Severity::Error,
            crate::app::Cause::Failed {
                failure,
                context: Some(client_state::view::MutationKind::CreateSession),
                target: None,
            },
            Some(master),
        );
    }

    /// The runtime stopped under a running launch.
    pub(crate) fn launch_runtime_stopped(&mut self) {
        for owner in [Owner::Setup, Owner::NewSession, Owner::Direct] {
            if let Some(launch) = self.launch_slot(owner).and_then(Option::as_mut)
                && launch.asked.take().is_some()
            {
                launch.failure = Some(IntentFailure::NotConnected);
            }
        }
    }
}
