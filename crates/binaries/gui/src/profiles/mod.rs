//! Model profiles, their creation wizard, edit forms, and provider catalogue.
//!
//! A typed key stays in the draft until the master stored it, so a failed
//! step never makes the user type it again; it is never shown or logged.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::ops::{Deref, DerefMut};
use std::time::Instant;

use client_state::re_exports::{IdempotencyKey, MasterId, ProfileId};
use client_state::view::{
    ContextWindow, IntentFailure, IntentId, LocalModelsView, ModelTarget, ModelView,
    ProbedLocalModelsView, ProfileView, ProviderKind, Q,
};

use crate::app::LayerId;
use crate::connection::SecretText;
use crate::form::{Draft, Submission};
use crate::model::Model;
use crate::projects::MasterChoice;
use crate::wizard::{Flow, Nav};

pub(crate) use check::ValidationIssue;
pub(crate) use kind::KindChoice;
pub(crate) use models::{ModelSearch, Picker, TICK};
pub(crate) use params::{ParamsDraft, ParamsMsg, ReasoningMode, efforts};
pub(crate) use routing::{PartitionChoice, RoutingDraft, RoutingMsg, SortChoice, Tri};
#[cfg(test)]
pub(crate) use routing::{parse_per_mtok, per_mtok_text};
pub(crate) use step::{Field, Step};
pub(crate) use submit::SubmitIssue;
pub(crate) use view::view;

mod check;
mod edit;
mod kind;
mod local_check;
mod local_probe;
mod models;
mod params;
mod replies;
mod routing;
mod step;
mod submit;
mod update;
mod view;
mod window;
mod wizard;

/// Longest profile name, in bytes (the registry's name bound).
pub(crate) const MAX_PROFILE_NAME: usize = client_state::view::MAX_INVITE_LABEL;

/// A listed profile being edited.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Editing {
    /// The profile as listed when the edit started; changes are sent against it.
    pub(crate) original: ProfileView,
}

/// One bounded saved-profile model check shown on the profile list.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LocalModelCheck {
    pub(crate) profile: Q<ProfileId>,
    pub(crate) profile_revision: u32,
    pub(crate) asked: Option<IntentId>,
    pub(crate) result: Option<LocalModelsView>,
    pub(crate) failed: bool,
}

/// What a submission phase does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Task {
    /// Creates the profile.
    Create,
    /// Stores the typed key on the profile just created.
    StoreKey,
    /// Sends the edited fields.
    UpdateFields,
    /// Replaces the stored key of the edited profile.
    ReplaceKey,
}

/// The profile list, creation wizard, or edit form on its mounted layer.
/// `Debug` redacts the key.
#[derive(Debug)]
pub(crate) struct ProfileForm {
    /// The wizard shows instead of the list.
    pub(crate) wizard: bool,
    pub(crate) flow: Flow,
    pub(crate) steps: Vec<Step>,
    pub(crate) submission: Option<Submission<Task, submit::SubmitIssue>>,
    /// The OpenAI-compatible draft was started from the local-server choice.
    pub(crate) local_server: bool,
    draft: Draft<ProfileValues>,
    phase_key: Option<IdempotencyKey>,
    /// The profile being edited; `None` adds one.
    pub(crate) editing: Option<Editing>,
    /// The name was typed, so a new model no longer renames the profile.
    pub(crate) name_typed: bool,
    /// The catalogue model picked, for its limits and reasoning support.
    pub(crate) picked: Option<ModelView>,
    /// Catalogue search text of the model step.
    pub(crate) query: String,
    /// Catalogue search text of the fallback picker.
    pub(crate) fallback_query: String,
    /// The typed model id field is open.
    pub(crate) manual: bool,
    /// API key; blank stores none. Kept until the master stored it.
    pub(crate) secret: SecretText,
    pub(crate) show_key: bool,
    /// While editing: a new key replaces the stored one.
    pub(crate) replace_key: bool,
    pub(crate) key_only: bool,
    /// The limits fields are open.
    pub(crate) limits_open: bool,
    /// The advanced routing fields are open.
    pub(crate) advanced: bool,
    /// The limits came from the catalogue pick.
    pub(crate) limits_from_catalogue: bool,
    /// The provider's model catalogue.
    pub(crate) search: ModelSearch,
    pub(crate) fallback_search: ModelSearch,
    /// The one pending or most recent saved-profile model check.
    pub(crate) local_model_check: Option<LocalModelCheck>,
    /// Profile saved while the local endpoint is being checked after writes.
    pub(crate) local_saved_profile: Option<ProfileView>,
    /// Latest one-shot discovery attempt for the unsaved endpoint.
    pub(crate) local_probe_asked: Option<IntentId>,
    pub(crate) local_probe_result: Option<ProbedLocalModelsView>,
    pub(crate) local_probe_failed: bool,
    /// Context size reported for the selected local model, if known.
    pub(crate) reported_context: Option<ContextWindow>,
    pub(crate) use_reported_context: bool,
    /// A reported size dropped with its model, restored if the user goes back to that model.
    dropped_window: Option<(ModelTarget, ContextWindow)>,
    /// The last outcome shown on the list.
    pub(crate) note: Option<ProfileFeedback>,
}

/// Ordinary editable values shared by creation and editing.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ProfileValues {
    /// The master to add to. A single master can be resolved implicitly.
    pub(crate) master: Option<MasterId>,
    pub(crate) name: String,
    pub(crate) kind: Option<ProviderKind>,
    pub(crate) model: String,
    pub(crate) base_url: String,
    pub(crate) params: ParamsDraft,
    pub(crate) routing: RoutingDraft,
}

impl From<&ProfileView> for ProfileValues {
    fn from(profile: &ProfileView) -> Self {
        Self {
            master: Some(profile.id.master()),
            name: profile.name.clone(),
            kind: Some(profile.provider.kind()),
            model: profile.model.clone(),
            base_url: profile.base_url.clone().unwrap_or_default(),
            params: ParamsDraft::from(&profile.params),
            routing: profile
                .provider
                .openrouter()
                .map(RoutingDraft::from)
                .unwrap_or_default(),
        }
    }
}

impl Deref for ProfileForm {
    type Target = ProfileValues;

    fn deref(&self) -> &Self::Target {
        self.draft.values()
    }
}

impl DerefMut for ProfileForm {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.draft.values_mut()
    }
}

impl Default for ProfileForm {
    fn default() -> Self {
        Self {
            wizard: false,
            flow: Flow::new(&[]),
            steps: Vec::new(),
            submission: None,
            local_server: false,
            draft: Draft::new(ProfileValues::default(), ProfileValues::default()),
            phase_key: None,
            editing: None,
            name_typed: false,
            picked: None,
            query: String::new(),
            fallback_query: String::new(),
            manual: false,
            secret: SecretText::default(),
            show_key: false,
            replace_key: false,
            key_only: false,
            limits_open: false,
            advanced: false,
            limits_from_catalogue: false,
            search: ModelSearch::default(),
            fallback_search: ModelSearch::default(),
            local_model_check: None,
            local_saved_profile: None,
            local_probe_asked: None,
            local_probe_result: None,
            local_probe_failed: false,
            reported_context: None,
            use_reported_context: true,
            dropped_window: None,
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
    Add(LayerId),
    Close(LayerId),
    /// Wizard navigation: Enter, Esc, Tab and the buttons.
    Nav(Nav),
    Save(LayerId),
    Master(MasterChoice),
    Name(String),
    Kind(KindChoice),
    /// Chooses the local OpenAI-compatible server preset.
    LocalServer,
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
    AllModels(Picker, bool),
    /// Asks for the catalogue again, refreshed by the master.
    RefreshModels(Picker),
    /// Asks for the next catalogue page.
    MoreModels(Picker),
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
    /// Checks models through one saved OpenAI-compatible profile.
    CheckModels(LayerId, MasterId, ProfileId),
    /// Discovers models through the draft local endpoint before saving.
    ProbeLocalModels,
    /// Adopts the sole model reported instead of the configured local model.
    UseSavedSuggestion(String),
    /// Opens key replacement for the saved profile after an auth check failure.
    ReplaceSavedKey,
    /// Selects one model returned by local endpoint discovery.
    LocalModel(client_state::view::LocalModelView),
    /// Opts in to a discovered context size.
    UseReportedContext(bool),
    /// Starts editing a listed profile.
    EditStart(LayerId, MasterId, ProfileId),
    /// Starts replacing a profile's key from the list.
    RekeyStart(MasterId, ProfileId),
    /// Starts replacing a key from the exact list that issued the action.
    RekeyFrom(LayerId, MasterId, ProfileId),
    /// Edits an input on the exact mounted form.
    InForm(LayerId, Box<ProfilesMsg>),
}

impl ProfileForm {
    pub(crate) const fn editing_form(&self) -> bool {
        !self.wizard && self.editing.is_some()
    }

    pub(crate) fn dirty(&self) -> bool {
        self.draft.is_dirty_by(Clone::clone) || !self.secret.is_blank()
    }

    fn acknowledge(&mut self, profile: &ProfileView) {
        let values = ProfileValues::from(profile);
        *self.draft.values_mut() = values.clone();
        self.draft.acknowledge(values);
        self.dropped_window = None;
        self.editing = Some(Editing {
            original: profile.clone(),
        });
    }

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
    Invalid(ValidationIssue),
    NoChanges,
    Unlisted,
    KeyReplaced(String),
}
