//! Model profiles: each master's list, a form that adds or edits one, the
//! provider's model catalogue, and replacing a stored profile's key.
//!
//! A key is typed into a secure field, moved into the intent on submit and
//! cleared from the form whatever the outcome; it is never shown or logged.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{ProfileView, ProviderKind};

use crate::connection::SecretText;
use crate::model::Model;
use crate::projects::MasterChoice;

pub(crate) use kind::KindChoice;
pub(crate) use models::{ModelSearch, TICK};
pub(crate) use params::{ParamsDraft, ParamsMsg, ReasoningMode};
pub(crate) use rekey::Rekey;
pub(crate) use routing::{PartitionChoice, RoutingDraft, RoutingMsg, SortChoice, Tri};
#[cfg(test)]
pub(crate) use routing::{parse_per_mtok, per_mtok_text};
pub(crate) use view::view;

pub(crate) use wizard::SetupStep;

mod edit;
mod kind;
mod models;
mod params;
mod rekey;
mod routing;
mod submit;
mod update;
mod view;
mod wizard;

/// Longest profile name, in bytes (the registry's name bound).
pub(crate) const MAX_PROFILE_NAME: usize = client_state::view::MAX_INVITE_LABEL;

/// A listed profile being edited.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Editing {
    /// The profile as listed when the edit started; changes are sent against it.
    pub(crate) original: ProfileView,
}

/// The profile screen. `Debug` redacts the key.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ProfileForm {
    /// Guided creation step; edits retain the full form.
    pub(crate) step: Option<SetupStep>,
    pub(crate) advanced: bool,
    pub(crate) first_session: bool,
    pub(crate) offer_session: bool,
    /// The master to add to; `None` picks the only one.
    pub(crate) master: Option<MasterId>,
    /// The profile being edited; `None` adds one.
    pub(crate) editing: Option<Editing>,
    /// Profile name.
    pub(crate) name: String,
    /// Provider kind; fixed while editing.
    pub(crate) kind: Option<ProviderKind>,
    /// Model.
    pub(crate) model: String,
    /// Custom base URL; blank means the provider default.
    pub(crate) base_url: String,
    /// API key; blank stores none. Not used while editing.
    pub(crate) secret: SecretText,
    /// Context, output and reasoning parameters.
    pub(crate) params: ParamsDraft,
    /// OpenRouter routing.
    pub(crate) routing: RoutingDraft,
    /// Whether the routing section is expanded.
    pub(crate) routing_open: bool,
    /// The provider's model catalogue.
    pub(crate) search: ModelSearch,
    /// The last outcome shown under the form.
    pub(crate) note: Option<String>,
    /// Whether an add or edit waits on the master.
    pub(crate) adding: bool,
    /// A stored profile's key being replaced.
    pub(crate) rekey: Option<Rekey>,
}

/// Profile screen events.
#[derive(Clone, Debug)]
pub(crate) enum ProfilesMsg {
    FirstSession,
    Open,
    Next,
    Back,
    Advanced(bool),
    Close,
    Master(MasterChoice),
    Name(String),
    Kind(KindChoice),
    Model(String),
    BaseUrl(String),
    Secret(SecretText),
    Params(ParamsMsg),
    Routing(RoutingMsg),
    /// Expands or collapses the routing section.
    RoutingOpen(bool),
    /// Shows or hides the catalogue list; showing an empty one searches it.
    Browse(bool),
    /// Lists catalogue models without tool support too.
    AllModels(bool),
    /// Asks for the catalogue again, refreshed by the master.
    RefreshModels,
    /// Asks for the next catalogue page.
    MoreModels,
    /// Uses a catalogue model and prefills its limits.
    PickModel(String),
    /// Appends a catalogue model to the fallbacks.
    AddFallback(String),
    /// A clock tick while a catalogue read waits on typing to pause.
    Tick(Instant),
    Submit,
    /// Reads a master's profiles and modes again.
    Refresh(MasterId),
    /// Starts editing a listed profile.
    EditStart(MasterId, ProfileId),
    /// Drops the edit and returns to adding.
    EditCancel,
    /// Starts replacing a profile's key.
    RekeyStart(MasterId, ProfileId),
    /// The new key changed.
    RekeySecret(SecretText),
    /// Sends the new key.
    RekeySubmit,
    /// Drops the replacement and its key.
    RekeyCancel,
}

impl ProfileForm {
    /// The master a profile goes to.
    pub(crate) fn target(&self, model: &Model) -> Option<MasterId> {
        if let Some(editing) = &self.editing {
            return Some(editing.original.id.master());
        }
        self.master.or(match model.masters.as_slice() {
            [only] => Some(only.id),
            _ => None,
        })
    }

    /// Whether the chosen kind is OpenRouter.
    pub(crate) fn is_openrouter(&self) -> bool {
        self.kind == Some(ProviderKind::OpenRouter)
    }
}
