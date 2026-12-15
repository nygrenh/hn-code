//! When Setup shows, and what its controls do.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{Fetch, MasterPhase, ProviderKind, ReadRequest, RemoteSource};
use iced::Task;

use crate::app::{App, Message};
use crate::connection::{AddForm, ConnectMode};
use crate::folder_pick::{FolderTarget, Picked};
use crate::launch::{Launch, Model, Owner, Project, Spec};

use super::{Detect, FoundState, SetupMsg, Source};

impl App {
    /// Whether the master list is known to hold no model profile.
    fn profiles_known(&self, master: MasterId) -> Option<usize> {
        let remote = self.profile_count_remote(master);
        (remote.source == RemoteSource::Live && matches!(remote.fetch, Fetch::Idle))
            .then_some(remote.value)
            .flatten()
    }

    /// The first master that can take a model right now.
    fn setup_target(&self) -> Option<MasterId> {
        self.model
            .masters
            .iter()
            .filter(|row| row.phase == MasterPhase::Ready)
            .find(|row| self.profiles_known(row.id) == Some(0))
            .map(|row| row.id)
    }

    /// Whether Setup replaces the window.
    pub(crate) fn setup_needed(&self) -> bool {
        self.setup.launch.is_some() || (!self.setup.finished && self.setup_wanted())
    }

    /// Whether nothing can run a session yet.
    fn setup_wanted(&self) -> bool {
        if self.sink.is_none() {
            return false;
        }
        let masters = &self.connection.masters;
        if masters.is_empty() {
            return true;
        }
        if masters.iter().any(|master| {
            self.profiles_known(master.id)
                .is_some_and(|count| count > 0)
        }) {
            return false;
        }
        if self.setup_target().is_some() {
            return true;
        }
        // A new computer with no history waits for its master instead of showing an empty window.
        self.model.list.sessions.is_empty()
            && self.model.list.projects.is_empty()
            && masters.iter().any(|master| {
                matches!(
                    master.phase,
                    MasterPhase::Connecting
                        | MasterPhase::Handshaking
                        | MasterPhase::Negotiating
                        | MasterPhase::Pairing
                        | MasterPhase::Disconnected
                        | MasterPhase::Backoff { .. }
                )
            })
    }

    /// Starts the search for a model server once a master can take a model.
    pub(crate) fn setup_sync(&mut self) {
        if self.setup.launch.is_none() && !self.setup_wanted() {
            if self.setup.finished || self.setup.master.is_some() {
                self.setup = super::Setup::default();
            }
            return;
        }
        if self.setup.finished {
            return;
        }
        let Some(master) = self.setup_target() else {
            return;
        };
        if self.setup.master != Some(master) {
            self.setup = super::Setup {
                master: Some(master),
                ..super::Setup::default()
            };
        }
        if matches!(self.setup.detect, Detect::Idle) {
            self.setup_probe();
            if self.master_is_local(master) {
                self.setup.folder = self.setup.folder.take().or_else(here);
            }
            self.submit(client_state::view::Intent::Read(
                ReadRequest::GetSessionDefaults(master),
            ));
        }
    }

    /// A new computer has no master yet: pairs with the one of this computer, once.
    pub(crate) fn setup_autopair(&mut self) -> Task<Message> {
        let c = &self.connection;
        let ready = matches!(c.local.state, crate::connection::LocalState::Running { .. })
            && c.local.busy.is_none()
            && !c.starting_local
            && c.pairing.is_none()
            && c.local_data_dir.is_some();
        if self.setup.paired_here
            || !ready
            || !c.masters.is_empty()
            || self.sink.is_none()
            || self.layers.add_draft_id().is_some()
            || !self.setup_needed()
        {
            return Task::none();
        }
        self.setup.paired_here = true;
        self.pair_local_here()
    }

    /// Whether Setup is starting or pairing the master of this computer.
    pub(crate) fn setup_starting_here(&self) -> bool {
        let c = &self.connection;
        self.setup.starting_here
            && (c.starting_local || c.pairing.is_some() || self.setup_form_hidden())
    }

    /// Whether the connect form Setup opened stays out of sight: only a failure shows it.
    pub(crate) fn setup_form_hidden(&self) -> bool {
        self.setup.starting_here
            && self.setup_needed()
            && self.layers.add_draft_id().is_some()
            && !self.connection.feedback_failed()
    }

    pub(crate) fn setup_update(&mut self, message: SetupMsg) -> Task<Message> {
        match message {
            SetupMsg::LookAgain => {
                self.setup.detect = Detect::Idle;
                self.setup.source = Source::Found;
                self.setup_sync();
            }
            SetupMsg::UseService(kind) => self.setup.source = Source::Service(kind),
            SetupMsg::UseFound => self.setup.source = Source::Found,
            SetupMsg::Key(key) => self.setup.key = key,
            SetupMsg::ShowKey(show) => self.setup.show_key = show,
            SetupMsg::CheckKey => self.setup_check_key(),
            SetupMsg::ModelId(text) => self.setup.model = text,
            SetupMsg::Address(text) => self.setup.address = text,
            SetupMsg::AddressOpen(open) => self.setup.address_open = open,
            SetupMsg::Models(open) => {
                if let Detect::Found {
                    state: FoundState::Listed { open: shown, .. },
                    ..
                } = &mut self.setup.detect
                {
                    *shown = open;
                }
            }
            SetupMsg::PickModel(index) => {
                if let Detect::Found {
                    state:
                        FoundState::Listed {
                            chosen,
                            open,
                            models,
                        },
                    ..
                } = &mut self.setup.detect
                    && index < models.len()
                {
                    *chosen = index;
                    *open = false;
                }
            }
            SetupMsg::Browse => {
                let local = self
                    .setup
                    .master
                    .is_some_and(|master| self.master_is_local(master));
                return self.folder_open(FolderTarget::Setup, local);
            }
            SetupMsg::Start => self.setup_start(),
            SetupMsg::Retry => self.launch_send(Owner::Setup),
            SetupMsg::Connect(ConnectMode::Local) => return self.pair_local_here(),
            SetupMsg::Connect(mode) => {
                self.layers.set_connect_form(Some(AddForm::new(mode)));
            }
            SetupMsg::Defaults => return self.defaults_open(self.setup.master),
        }
        Task::none()
    }

    fn setup_start(&mut self) {
        let ready = self
            .setup
            .master
            .is_some_and(|master| self.profile_master_ready(Some(master)));
        if self.setup.blocked(ready).is_some() {
            return;
        }
        let (Some(master), Ok(profile), Some(folder)) = (
            self.setup.master,
            self.setup.profile(),
            self.setup.folder.clone(),
        ) else {
            return;
        };
        let spec = Spec {
            profile: Some(profile),
            project: Project::Folder {
                name: folder.name,
                path: folder.path,
            },
            model: Model::Saved,
        };
        self.setup.launch = Some(Launch::new(master, spec));
        self.launch_send(Owner::Setup);
    }

    /// A folder picked for Setup.
    pub(crate) fn setup_folder(&mut self, picked: Picked) {
        self.setup.folder = Some(picked);
    }
}

/// The folder hn-code was started in, when it is a repository.
fn here() -> Option<Picked> {
    let dir = std::env::current_dir().ok()?;
    crate::folder_pick::check_here(&dir)
}
