//! Opening the new-session screen and starting from it.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId, ProjectId};
use client_state::view::{MasterPhase, Permission, Q, SessionDefaults};
use iced::Task;

use crate::app::{App, Message};
use crate::folder_pick::{FolderTarget, Picked};
use crate::launch::{Launch, Model, Owner, Project, Spec};

use super::{NewSession, NewSessionMsg, Where};

impl App {
    /// The master a new session goes to: the active session's, else a ready one.
    pub(crate) fn new_session_master(&self) -> Option<MasterId> {
        self.active
            .map(|session| session.master())
            .filter(|master| self.profile_master_ready(Some(*master)))
            .or_else(|| {
                self.model
                    .masters
                    .iter()
                    .find(|row| row.phase == MasterPhase::Ready)
                    .map(|row| row.id)
            })
    }

    /// The saved defaults of `master`, once read.
    pub(crate) fn session_defaults(&self, master: MasterId) -> Option<SessionDefaults> {
        let read = client_state::view::ReadRequest::GetSessionDefaults(master);
        match self.model.remote(&read).value.as_deref() {
            Some(client_state::view::IntentReply::SessionDefaults(defaults)) => Some(*defaults),
            _ => None,
        }
    }

    /// The model a session gets when none is chosen: the saved default, else the first profile.
    pub(crate) fn default_model(&self, master: MasterId) -> Model {
        if self
            .session_defaults(master)
            .is_some_and(|defaults| defaults.default_profile.is_some())
        {
            return Model::Saved;
        }
        self.catalog
            .offers
            .get(&master)
            .and_then(|offers| offers.profiles.first())
            .map_or(Model::Saved, |profile| Model::Profile(*profile.id.id()))
    }

    /// Whether the master runs on this computer, so its folders can be listed.
    pub(crate) fn master_is_local(&self, master: MasterId) -> bool {
        self.connection
            .entry(master)
            .is_some_and(crate::connection::is_loopback)
    }

    pub(crate) fn new_session_update(&mut self, message: NewSessionMsg) -> Task<Message> {
        match message {
            NewSessionMsg::Open => return self.new_session_open(),
            NewSessionMsg::Project(project) => {
                if let Some(screen) = self.layers.new_session_mut() {
                    screen.place = Where::Project(project);
                }
            }
            NewSessionMsg::Folder => {
                if let Some(screen) = self.layers.new_session_mut()
                    && let Some(folder) = screen.folder.clone()
                {
                    screen.place = Where::Folder(folder);
                }
            }
            NewSessionMsg::Browse => {
                let local = self
                    .layers
                    .new_session()
                    .is_some_and(|screen| self.master_is_local(screen.master));
                return self.folder_open(FolderTarget::NewSession, local);
            }
            NewSessionMsg::Model(model) => {
                if let Some(screen) = self.layers.new_session_mut() {
                    screen.model = model;
                }
            }
            NewSessionMsg::Advanced(open) => {
                if let Some(screen) = self.layers.new_session_mut() {
                    screen.advanced = open;
                }
            }
            NewSessionMsg::Start => self.new_session_start(),
            NewSessionMsg::Retry => self.launch_send(Owner::NewSession),
            NewSessionMsg::Defaults => {
                let master = self.layers.new_session().map(|screen| screen.master);
                return self.defaults_open(master);
            }
        }
        Task::none()
    }

    fn new_session_open(&mut self) -> Task<Message> {
        if self.layers.new_session().is_some() {
            return Task::none();
        }
        let Some(master) = self.new_session_master() else {
            return Task::none();
        };
        let active = self
            .active
            .and_then(|session| self.model.row(session))
            .and_then(|row| self.model.project_of(row))
            .map(|project| project.id)
            .filter(|project| project.master() == master);
        let open: Vec<_> = self
            .model
            .list
            .projects
            .iter()
            .filter(|project| !project.archived && project.id.master() == master)
            .map(|project| project.id)
            .collect();
        let place = match (active, open.as_slice()) {
            (Some(project), _) | (None, &[project]) => Where::Project(project),
            _ => Where::None,
        };
        let model = self.default_model(master);
        self.layers.set_new_session(Some(NewSession {
            master,
            place,
            folder: None,
            model,
            advanced: false,
            launch: None,
        }));
        self.submit(client_state::view::Intent::Read(
            client_state::view::ReadRequest::GetSessionDefaults(master),
        ));
        Task::none()
    }

    fn new_session_start(&mut self) {
        let Some(screen) = self.layers.new_session() else {
            return;
        };
        if screen.launch.is_some() {
            return;
        }
        let project = match &screen.place {
            Where::None => return,
            Where::Project(project) => Project::Known(*project),
            Where::Folder(folder) => Project::Folder {
                name: folder.name.clone(),
                path: folder.path.clone(),
            },
        };
        let spec = Spec {
            profile: None,
            project,
            model: screen.model,
        };
        let master = screen.master;
        if let Some(screen) = self.layers.new_session_mut() {
            screen.launch = Some(Launch::new(master, spec));
        }
        self.launch_send(Owner::NewSession);
    }

    /// A folder picked for the new-session screen.
    pub(crate) fn new_session_folder(&mut self, picked: Picked) {
        if let Some(screen) = self.layers.new_session_mut() {
            screen.place = Where::Folder(picked.clone());
            screen.folder = Some(picked);
        }
    }

    /// Starts a session in `project` with the saved defaults, without a screen.
    pub(crate) fn session_direct(&mut self, project: Q<ProjectId>) {
        if self.catalog.direct.is_some() {
            return;
        }
        let master = project.master();
        let spec = Spec {
            profile: None,
            project: Project::Known(project),
            model: self.default_model(master),
        };
        self.catalog.direct = Some(Launch::new(master, spec));
        self.launch_send(Owner::Direct);
    }
}
