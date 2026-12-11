//! Model profiles: each master's list, a step-by-step wizard that adds or
//! edits one, the provider's model catalogue, and replacing a stored key.
//!
//! A typed key stays in the draft until the master stored it, so a failed
//! step never makes the user type it again; it is never shown or logged.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{ModelView, ProfileView, ProviderKind};

use crate::connection::SecretText;
use crate::model::Model;
use crate::projects::MasterChoice;
use crate::wizard::{Flow, Nav};

pub(crate) use kind::KindChoice;
pub(crate) use models::{ModelSearch, TICK};
pub(crate) use params::{ParamsDraft, ParamsMsg, ReasoningMode};
pub(crate) use rekey::{Rekey, view as rekey_view};
pub(crate) use routing::{PartitionChoice, RoutingDraft, RoutingMsg, SortChoice, Tri};
#[cfg(test)]
pub(crate) use routing::{parse_per_mtok, per_mtok_text};
pub(crate) use step::{Field, Step};
pub(crate) use view::view;

mod check;
mod edit;
mod kind;
mod models;
mod params;
mod rekey;
mod replies;
mod routing;
mod step;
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

/// What a submission phase does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Task {
    /// Creates the profile.
    Create,
    /// Stores the typed key on the profile just created.
    StoreKey,
    /// Sends the edited fields.
    Save,
    /// Replaces the stored key of the edited profile.
    ReplaceKey,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProfileAction {
    Create,
    Save,
    Key,
}

/// The profile screen: the list, or the wizard once one is started.
/// `Debug` redacts the key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ProfileForm {
    /// The wizard shows instead of the list.
    pub(crate) wizard: bool,
    /// Leaving the wizard returns to the list.
    pub(crate) from_list: bool,
    pub(crate) flow: Flow,
    /// The steps that apply to the draft, parallel to the flow's titles.
    pub(crate) steps: Vec<Step>,
    /// The work of a running submission, parallel to its phases.
    pub(crate) tasks: Vec<Task>,
    /// The profile was created by this wizard.
    pub(crate) fresh: bool,
    /// The last create may have reached the master without an answer.
    pub(crate) unsure: bool,
    /// A retry waits for the master's profile list before it decides.
    pub(crate) checking: Option<client_state::view::IntentId>,
    pub(crate) changing: Option<(client_state::view::IntentId, ProfileAction)>,
    /// The master to add to; `None` picks the only one.
    pub(crate) master: Option<MasterId>,
    /// The profile being edited; `None` adds one.
    pub(crate) editing: Option<Editing>,
    pub(crate) name: String,
    /// The name was typed, so a new model no longer renames the profile.
    pub(crate) name_typed: bool,
    /// Provider kind; fixed while editing.
    pub(crate) kind: Option<ProviderKind>,
    /// The model id.
    pub(crate) model: String,
    /// The catalogue model picked, for its limits and reasoning support.
    pub(crate) picked: Option<ModelView>,
    /// Catalogue search text of the model step.
    pub(crate) query: String,
    /// Catalogue search text of the fallback picker.
    pub(crate) fallback_query: String,
    /// The typed model id field is open.
    pub(crate) manual: bool,
    /// Custom base URL; blank means the provider default.
    pub(crate) base_url: String,
    /// API key; blank stores none. Kept until the master stored it.
    pub(crate) secret: SecretText,
    pub(crate) show_key: bool,
    /// While editing: a new key replaces the stored one.
    pub(crate) replace_key: bool,
    /// The limits fields are open.
    pub(crate) limits_open: bool,
    /// The advanced routing fields are open.
    pub(crate) advanced: bool,
    /// The limits came from the catalogue pick.
    pub(crate) limits_from_catalogue: bool,
    pub(crate) params: ParamsDraft,
    pub(crate) routing: RoutingDraft,
    /// The provider's model catalogue.
    pub(crate) search: ModelSearch,
    /// The last outcome shown on the list.
    pub(crate) note: Option<ProfileFeedback>,
}

impl Default for ProfileForm {
    fn default() -> Self {
        Self {
            wizard: false,
            from_list: false,
            flow: Flow::new(&[]),
            steps: Vec::new(),
            tasks: Vec::new(),
            fresh: false,
            unsure: false,
            checking: None,
            changing: None,
            master: None,
            editing: None,
            name: String::new(),
            name_typed: false,
            kind: None,
            model: String::new(),
            picked: None,
            query: String::new(),
            fallback_query: String::new(),
            manual: false,
            base_url: String::new(),
            secret: SecretText::default(),
            show_key: false,
            replace_key: false,
            limits_open: false,
            advanced: false,
            limits_from_catalogue: false,
            params: ParamsDraft::default(),
            routing: RoutingDraft::default(),
            search: ModelSearch::default(),
            note: None,
        }
    }
}

/// Profile screen events.
#[derive(Clone, Debug)]
pub(crate) enum ProfilesMsg {
    /// Opens the list.
    Open,
    /// Starts the wizard for a new profile.
    Add,
    Close,
    /// Wizard navigation: Enter, Esc, Tab and the buttons.
    Nav(Nav),
    Master(MasterChoice),
    Name(String),
    Kind(KindChoice),
    Model(String),
    /// Catalogue search text of the model step.
    Query(String),
    /// Catalogue search text of the fallback picker.
    FallbackQuery(String),
    /// Opens or closes the typed model id field.
    Manual(bool),
    BaseUrl(String),
    Secret(SecretText),
    ShowKey(bool),
    /// While editing: keep or replace the stored key.
    ReplaceKey(bool),
    Params(ParamsMsg),
    Routing(RoutingMsg),
    /// Opens or closes the limits fields.
    Limits(bool),
    /// Opens or closes the advanced routing fields.
    Advanced(bool),
    /// Lists catalogue models without tool support too.
    AllModels(bool),
    /// Asks for the catalogue again, refreshed by the master.
    RefreshModels,
    /// Asks for the next catalogue page.
    MoreModels,
    /// Uses a catalogue model and fills its limits.
    PickModel(String),
    /// Adds a model to the fallbacks.
    AddFallback(String),
    /// Removes a model from the fallbacks.
    RemoveFallback(String),
    /// A clock tick while a catalogue read waits on typing to pause.
    Tick(Instant),
    /// Reads a master's profiles and modes again.
    Refresh(MasterId),
    /// Starts editing a listed profile.
    EditStart(MasterId, ProfileId),
    /// Starts replacing a profile's key from the list.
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ProfileFeedback {
    Invalid(&'static str),
    NoChanges,
    Unlisted,
    KeyReplaced(String),
}
