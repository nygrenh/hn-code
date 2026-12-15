//! First-run Setup: connect a model and pick a project, then start the first session.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{IntentId, LocalModelView, LocalServerScan, ProviderKind};

use crate::connection::SecretText;
use crate::folder_pick::Picked;
use crate::launch::Launch;

pub(crate) use view::{Props, Stage, body, view};

mod detect;
mod screen;
mod spec;
mod update;
mod view;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug)]
pub(crate) enum SetupMsg {
    /// Looks for a server again.
    LookAgain,
    /// Leaves the found server for a service.
    UseService(ProviderKind),
    /// Goes back to the found server.
    UseFound,
    Key(SecretText),
    ShowKey(bool),
    /// Checks the typed key against the found server.
    CheckKey,
    ModelId(String),
    Address(String),
    /// Opens or closes the server address field.
    AddressOpen(bool),
    /// Opens or closes the models of the found server.
    Models(bool),
    PickModel(usize),
    Browse,
    Start,
    /// Sends the failed step again.
    Retry,
    /// Opens the connect form for this computer or another one.
    Connect(crate::connection::ConnectMode),
    /// Opens the saved session defaults.
    Defaults,
}

/// What the key of a found server did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum KeyCheck {
    Idle,
    Checking(IntentId),
    /// The server answered the key with this status.
    Refused(client_state::view::LocalModelListStatus),
}

/// What the search for a local model server found.
#[derive(Clone, Debug)]
pub(crate) enum Detect {
    /// Not started.
    Idle,
    /// Asking every candidate address; the scan keeps the answers so far.
    Scanning {
        asked: Vec<(&'static str, IntentId)>,
        scan: LocalServerScan,
    },
    /// The server at `url` answered.
    Found { url: String, state: FoundState },
    /// Nothing answered.
    NotFound,
}

#[derive(Clone, Debug)]
pub(crate) enum FoundState {
    /// The server wants a key before it lists models.
    NeedsKey(KeyCheck),
    Listed {
        models: Vec<LocalModelView>,
        chosen: usize,
        open: bool,
    },
}

/// Where the model comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Source {
    /// The server that was found, when one was.
    Found,
    Service(ProviderKind),
}

/// The Setup screen's state.
#[derive(Debug)]
pub(crate) struct Setup {
    /// A session was started; Setup stays away until its master lists a model.
    pub(crate) finished: bool,
    /// Pairing with the master of this computer was tried.
    pub(crate) paired_here: bool,
    /// Setup started the master of this computer and its pairing has not finished.
    pub(crate) starting_here: bool,
    pub(crate) master: Option<MasterId>,
    pub(crate) detect: Detect,
    pub(crate) source: Source,
    pub(crate) key: SecretText,
    pub(crate) show_key: bool,
    pub(crate) model: String,
    pub(crate) address: String,
    pub(crate) address_open: bool,
    pub(crate) folder: Option<Picked>,
    pub(crate) launch: Option<Launch>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            finished: false,
            paired_here: false,
            starting_here: false,
            master: None,
            detect: Detect::Idle,
            source: Source::Found,
            key: SecretText::default(),
            show_key: false,
            model: String::new(),
            address: String::new(),
            address_open: false,
            folder: None,
            launch: None,
        }
    }
}
