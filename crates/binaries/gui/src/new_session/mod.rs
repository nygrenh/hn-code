//! The new-session screen: a project, the saved defaults, and one button.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId, ProjectId};
use client_state::view::Q;

use crate::folder_pick::Picked;
use crate::launch::{Launch, Model};

pub(crate) use view::{ProjectRow, Props, body, view};

mod props;
mod update;
mod view;

#[derive(Clone, Debug)]
pub(crate) enum NewSessionMsg {
    Open,
    /// Picks a project that is already registered.
    Project(Q<ProjectId>),
    /// Picks the folder chosen in the browser.
    Folder,
    Browse,
    Model(Model),
    Advanced(bool),
    Start,
    Retry,
    /// Opens the saved defaults.
    Defaults,
}

/// What the screen starts the session in.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Where {
    None,
    Project(Q<ProjectId>),
    /// A folder still to register.
    Folder(Picked),
}

/// The new-session screen's state.
#[derive(Debug)]
pub(crate) struct NewSession {
    pub(crate) master: MasterId,
    pub(crate) place: Where,
    /// A folder picked in the browser, kept while a project is chosen instead.
    pub(crate) folder: Option<Picked>,
    pub(crate) model: Model,
    pub(crate) advanced: bool,
    pub(crate) launch: Option<Launch>,
}
