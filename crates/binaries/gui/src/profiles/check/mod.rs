//! Per-step validation: every message names the field and what to do, and
//! the primary button shows the first one as its reason.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{Fetch, IntentReply, MasterPhase, ProviderKind, ReadRequest, Remote};

use crate::app::App;

use super::{Field, MAX_PROFILE_NAME, ProfileForm, Step};

/// A validation message and the field it is about.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Issue {
    pub(crate) field: Field,
    pub(crate) text: String,
}

fn issue(field: Field, text: impl Into<String>) -> Issue {
    Issue {
        field,
        text: text.into(),
    }
}

impl App {
    /// The label of the master a profile goes to.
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

    /// Everything wrong with `step` of the draft.
    pub(crate) fn profile_issues(&self, form: &ProfileForm, step: Step) -> Vec<Issue> {
        let mut found = Vec::new();
        match step {
            Step::Provider => self.provider_issues(form, &mut found),
            Step::Connection => connection_issues(form, &mut found),
            Step::Model => model_issues(form, &mut found),
            Step::Reasoning => {
                if let Some(kind) = form.kind
                    && let Err(why) = form.params.reasoning(kind)
                {
                    found.push(issue(Field::Reasoning, why));
                }
            }
            Step::Routing => {
                if form.is_openrouter()
                    && let Err(why) = form.routing.to_view(form.model.trim())
                {
                    found.push(issue(Field::Routing, why));
                }
            }
            Step::Name => self.name_issues(form, &mut found),
            Step::Review => {
                for earlier in form.steps.iter().filter(|s| **s != Step::Review) {
                    found.extend(self.profile_issues(form, *earlier));
                }
                if found.is_empty() && form.editing.is_some() && !form.has_changes(&self.model) {
                    found.push(issue(Field::Unchanged, "Change something first"));
                }
            }
        }
        found
    }

    /// The message about `field` on `step`, if there is one.
    pub(crate) fn profile_issue(
        &self,
        form: &ProfileForm,
        step: Step,
        field: Field,
    ) -> Option<String> {
        self.profile_issues(form, step)
            .into_iter()
            .find(|i| i.field == field)
            .map(|i| i.text)
    }

    /// Why the current step cannot advance.
    pub(crate) fn profile_blocked(&self, form: &ProfileForm) -> Option<String> {
        self.profile_issues(form, form.current_step())
            .into_iter()
            .next()
            .map(|i| i.text)
    }

    fn provider_issues(&self, form: &ProfileForm, found: &mut Vec<Issue>) {
        let target = form.target(&self.model);
        let label = self.profile_master_label(target);
        if target.is_none() {
            found.push(issue(Field::Master, "Choose which master gets the model"));
            return;
        }
        let remote = self.provider_kinds_remote(target);
        match (remote.value, remote.fetch) {
            (None, Fetch::Idle | Fetch::InFlight) if !self.profile_master_ready(target) => found
                .push(issue(
                    Field::Provider,
                    format!("Waiting for {label} to connect"),
                )),
            (None, Fetch::Idle | Fetch::InFlight) => found.push(issue(
                Field::Provider,
                format!("Loading providers from {label}…"),
            )),
            (None, Fetch::Failed(_)) => found.push(issue(
                Field::Provider,
                format!("Could not read the providers from {label}"),
            )),
            (Some(_), _) if form.kind.is_none() => {
                found.push(issue(Field::Provider, "Choose a provider"));
            }
            (Some(_), _) => {}
        }
    }

    fn name_issues(&self, form: &ProfileForm, found: &mut Vec<Issue>) {
        let name = form.name.trim();
        if name.is_empty() {
            found.push(issue(Field::Name, "Give the profile a name"));
        } else if name.len() > MAX_PROFILE_NAME {
            found.push(issue(
                Field::Name,
                format!("A name is at most {MAX_PROFILE_NAME} characters"),
            ));
        } else if self.name_taken(form, name) {
            found.push(issue(
                Field::Name,
                "A profile with that name already exists; choose another",
            ));
        }
    }

    fn name_taken(&self, form: &ProfileForm, name: &str) -> bool {
        let Some(master) = form.target(&self.model) else {
            return false;
        };
        let own = form.editing.as_ref().map(|e| e.original.id);
        self.catalog.offers.get(&master).is_some_and(|offers| {
            offers
                .profiles
                .iter()
                .any(|p| Some(p.id) != own && p.name.eq_ignore_ascii_case(name))
        })
    }
}

fn connection_issues(form: &ProfileForm, found: &mut Vec<Issue>) {
    let url = form.base_url.trim();
    if !(url.is_empty() || url.starts_with("https://") || url.starts_with("http://")) {
        found.push(issue(
            Field::BaseUrl,
            "The address must start with http:// or https://",
        ));
    }
    if form.editing.is_none() {
        if form.kind == Some(ProviderKind::OpenRouter) && form.secret.is_blank() {
            found.push(issue(Field::Key, "Enter your OpenRouter API key"));
        }
    } else if form.replace_key && form.secret.is_blank() {
        found.push(issue(
            Field::Key,
            "Type the new key, or choose to keep the current one",
        ));
    }
}

fn model_issues(form: &ProfileForm, found: &mut Vec<Issue>) {
    if form.model.trim().is_empty() {
        found.push(issue(Field::Model, "Choose a model or type its id"));
    }
    if let Err(why) = form.params.limits() {
        found.push(issue(Field::Limits, why));
    }
}
