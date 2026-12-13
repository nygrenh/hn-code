//! Profile validation and separate availability checks for the mounted flow.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{Fetch, IntentReply, MasterPhase, ProviderKind, ReadRequest, Remote};

use crate::app::App;
use crate::form::{FieldIssue, Validate};

use super::params::ParamsIssue;
use super::routing::RoutingIssue;
use super::{Field, MAX_PROFILE_NAME, ProfileForm, Step};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ValidationIssue {
    Master,
    Provider,
    UnsupportedProvider,
    Name,
    NameTooLong,
    NameTaken,
    Model,
    BaseUrl,
    LocalAddress,
    KeyRequired,
    ReplacementKeyRequired,
    Params(ParamsIssue),
    Routing(RoutingIssue),
}

impl ValidationIssue {
    pub(crate) const fn text(self) -> &'static str {
        match self {
            Self::Master => "Choose which master gets the model",
            Self::Provider => "Choose a provider",
            Self::UnsupportedProvider => "This provider needs a newer hn-code",
            Self::Name => "Give the profile a name",
            Self::NameTooLong => "The profile name is too long",
            Self::NameTaken => "A profile with that name already exists; choose another",
            Self::Model => "Choose a model or type its id",
            Self::BaseUrl => "Enter a server address starting with http:// or https://",
            Self::LocalAddress => {
                "Use a local server address with a loopback IP and a root or /v1 path"
            }
            Self::KeyRequired => "Enter your OpenRouter API key",
            Self::ReplacementKeyRequired => "Type the new API key",
            Self::Params(issue) => issue.text(),
            Self::Routing(issue) => issue.text(),
        }
    }
}

pub(super) fn address_valid(text: &str) -> bool {
    text.is_empty()
        || text
            .strip_prefix("https://")
            .or_else(|| text.strip_prefix("http://"))
            .is_some_and(|host| !host.is_empty())
}

impl Validate for ProfileForm {
    type Field = Field;
    type Issue = ValidationIssue;

    fn validate(&self) -> Vec<FieldIssue<Field, ValidationIssue>> {
        let mut found = Vec::new();
        let mut push = |field, issue| found.push(FieldIssue { field, issue });
        if self.key_only {
            if self.secret.is_blank() {
                push(Field::Key, ValidationIssue::ReplacementKeyRequired);
            }
            return found;
        }
        match self.kind {
            None => push(Field::Provider, ValidationIssue::Provider),
            Some(ProviderKind::Unknown(_)) if self.editing.is_none() => {
                push(Field::Provider, ValidationIssue::UnsupportedProvider);
            }
            Some(_) => {}
        }
        if !address_valid(self.base_url.trim()) {
            push(
                Field::BaseUrl,
                if self.local_server {
                    ValidationIssue::LocalAddress
                } else {
                    ValidationIssue::BaseUrl
                },
            );
        } else if self.local_server && self.base_url.trim().is_empty() {
            push(Field::BaseUrl, ValidationIssue::LocalAddress);
        }
        if self.secret.is_blank() {
            if self.editing.is_none() && self.is_openrouter() {
                push(Field::Key, ValidationIssue::KeyRequired);
            } else if self.replace_key {
                push(Field::Key, ValidationIssue::ReplacementKeyRequired);
            }
        }
        if self.model.trim().is_empty() {
            push(Field::Model, ValidationIssue::Model);
        } else if self.local_server
            && self.editing.is_none()
            && !self.local_probe_result.as_ref().is_some_and(|result| {
                result.status == client_state::view::LocalModelListStatus::Listed
                    && result
                        .models
                        .iter()
                        .any(|model| model.id == self.model.trim())
            })
        {
            push(Field::Model, ValidationIssue::Model);
        }
        if let Err(issue) = self.params.limits() {
            push(Field::Limits, ValidationIssue::Params(issue));
        } else if let Some(kind) = self.kind
            && let Err(issue) = self.checked_params(kind)
        {
            push(Field::Reasoning, ValidationIssue::Params(issue));
        }
        if self.is_openrouter()
            && let Err(issue) = self.checked_routing(self.model.trim())
        {
            push(Field::Routing, ValidationIssue::Routing(issue));
        }
        let name = self.name.trim();
        if name.is_empty() {
            push(Field::Name, ValidationIssue::Name);
        } else if name.len() > MAX_PROFILE_NAME {
            push(Field::Name, ValidationIssue::NameTooLong);
        }
        found
    }
}

fn step_owns(step: Step, field: Field) -> bool {
    matches!(
        (step, field),
        (Step::Provider, Field::Master | Field::Provider)
            | (Step::Connection, Field::Key | Field::BaseUrl)
            | (Step::Model, Field::Model | Field::Limits)
            | (Step::Reasoning, Field::Reasoning)
            | (Step::Routing, Field::Routing)
            | (Step::Name, Field::Name)
            | (Step::Review, _)
    )
}

impl App {
    pub(crate) fn profile_master_label(&self, master: Option<MasterId>) -> String {
        master.and_then(|id| self.model.master(id)).map_or_else(
            || "the master".to_owned(),
            |m| crate::connection::master_place(&m.label),
        )
    }

    pub(crate) fn provider_kinds_remote(
        &self,
        master: Option<MasterId>,
    ) -> Remote<Vec<(ProviderKind, String)>> {
        let Some(master) = master else {
            return Remote::default();
        };
        let Remote {
            value,
            fetch,
            source,
        } = self.model.remote(&ReadRequest::GetMasterInfo(master));
        let value = match value.as_deref() {
            Some(IntentReply::MasterInfo(info)) => Some(info.provider_kinds.clone()),
            Some(_) | None => None,
        };
        Remote {
            value,
            fetch,
            source,
        }
    }

    pub(crate) fn profile_master_ready(&self, master: Option<MasterId>) -> bool {
        master
            .and_then(|id| self.model.master(id))
            .is_some_and(|row| row.phase == MasterPhase::Ready)
    }

    pub(super) fn name_taken(&self, form: &ProfileForm) -> bool {
        let own = form.editing.as_ref().map(|editing| editing.original.id);
        let name = form.name.trim();
        form.target(&self.model)
            .and_then(|master| self.catalog.offers.get(&master))
            .is_some_and(|offers| {
                offers
                    .profiles
                    .iter()
                    .any(|p| Some(p.id) != own && p.name.eq_ignore_ascii_case(name))
            })
    }

    pub(super) fn validation_issue(&self, form: &ProfileForm) -> Option<ValidationIssue> {
        if form.target(&self.model).is_none() {
            return Some(ValidationIssue::Master);
        }
        form.validate()
            .first()
            .map(|issue| issue.issue)
            .or_else(|| {
                (!form.key_only && self.name_taken(form)).then_some(ValidationIssue::NameTaken)
            })
    }

    pub(crate) fn profile_issue(
        &self,
        form: &ProfileForm,
        step: Step,
        field: Field,
    ) -> Option<String> {
        if !step_owns(step, field) {
            return None;
        }
        let target = form.target(&self.model);
        let availability = match field {
            Field::Master if target.is_none() => Some(ValidationIssue::Master.text().into()),
            Field::Provider if form.wizard && target.is_some() => {
                let remote = self.provider_kinds_remote(target);
                let label = self.profile_master_label(target);
                match (remote.value, remote.fetch) {
                    (None, Fetch::Idle | Fetch::InFlight) if !self.profile_master_ready(target) => {
                        Some(format!("Waiting for {label} to connect"))
                    }
                    (None, Fetch::Idle | Fetch::InFlight) => {
                        Some(format!("Loading providers from {label}…"))
                    }
                    (None, Fetch::Failed(_)) => {
                        Some(format!("Could not read the providers from {label}"))
                    }
                    (Some(_), _) => None,
                }
            }
            _ => None,
        };
        availability
            .or_else(|| {
                form.validate()
                    .into_iter()
                    .find(|issue| issue.field == field)
                    .map(|issue| issue.issue.text().into())
            })
            .or_else(|| {
                (field == Field::Name && self.name_taken(form))
                    .then(|| ValidationIssue::NameTaken.text().into())
            })
    }

    pub(crate) fn profile_blocked(&self, form: &ProfileForm) -> Option<String> {
        let fields = [
            Field::Master,
            Field::Provider,
            Field::Key,
            Field::BaseUrl,
            Field::Model,
            Field::Limits,
            Field::Reasoning,
            Field::Routing,
            Field::Name,
        ];
        fields
            .into_iter()
            .find_map(|field| self.profile_issue(form, form.current_step(), field))
    }
}
