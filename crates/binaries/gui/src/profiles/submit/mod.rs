//! The draft becomes an `AddProfile` or `UpdateProfile`, then the key is
//! stored in a phase of its own so a failure never costs the typed key.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{
    BaseUrlChange, Mutation, OpenRouterView, ProfileParams, ProviderKind, ProviderView,
};

use crate::model::Model;

use super::params::ParamsIssue;
use super::routing::RoutingIssue;
use super::{Editing, ProfileForm, ValidationIssue};

pub(super) use phases::Attempt;
pub(crate) use phases::SubmitIssue;

mod phases;

/// A draft that passed the local checks.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Checked {
    pub(crate) master: MasterId,
    pub(crate) name: String,
    pub(crate) provider: ProviderView,
    pub(crate) model: String,
    pub(crate) base_url: Option<String>,
    pub(crate) params: ProfileParams,
}

impl ProfileForm {
    /// The fields to send, or why they cannot be sent.
    pub(crate) fn check(&self, model: &Model) -> Result<Checked, ValidationIssue> {
        let master = self.target(model).ok_or(ValidationIssue::Master)?;
        let kind = self.kind.ok_or(ValidationIssue::Provider)?;
        let name = self.name.trim();
        let model_name = self.model.trim();
        let base_url = self.base_url.trim();
        let provider = match kind {
            ProviderKind::OpenAi => ProviderView::OpenAi,
            ProviderKind::OpenRouter => ProviderView::OpenRouter(Box::new(
                self.checked_routing(model_name)
                    .map_err(ValidationIssue::Routing)?,
            )),
            ProviderKind::Unknown(_) => self
                .editing
                .as_ref()
                .map(|editing| editing.original.provider.clone())
                .ok_or(ValidationIssue::UnsupportedProvider)?,
        };
        Ok(Checked {
            master,
            name: name.to_owned(),
            provider,
            model: model_name.to_owned(),
            base_url: (!base_url.is_empty()).then(|| base_url.to_owned()),
            params: self.checked_params(kind).map_err(ValidationIssue::Params)?,
        })
    }

    /// The edit to send: only what differs from the listed profile; `None` when nothing does.
    pub(super) fn update(&self, editing: &Editing, checked: Checked) -> Option<Mutation> {
        let was = &editing.original;
        let changed = |new: &str, old: &str| (new != old).then(|| new.to_owned());
        let base_url = match (&checked.base_url, &was.base_url) {
            (new, old) if new == old => BaseUrlChange::Keep,
            (Some(url), _) => BaseUrlChange::Set(url.clone()),
            (None, _) => BaseUrlChange::Clear,
        };
        // Drafts are compared, so codes this build does not know are kept unless edited.
        let params = (checked.params != was.params).then_some(checked.params);
        let openrouter = match (&checked.provider, was.provider.openrouter()) {
            (ProviderView::OpenRouter(new), Some(old)) if new.as_ref() != old => Some(new.clone()),
            _ => None,
        };
        let edit = Mutation::UpdateProfile {
            master: checked.master,
            profile: *was.id.id(),
            expected_revision: was.revision,
            name: changed(&checked.name, &was.name),
            model: changed(&checked.model, &was.model),
            base_url,
            params,
            openrouter,
        };
        let unchanged = matches!(
            &edit,
            Mutation::UpdateProfile {
                name: None,
                model: None,
                base_url: BaseUrlChange::Keep,
                params: None,
                openrouter: None,
                ..
            }
        );
        (!unchanged).then_some(edit)
    }

    pub(super) fn checked_params(&self, kind: ProviderKind) -> Result<ProfileParams, ParamsIssue> {
        let params = self.effective_params();
        let Some(editing) = &self.editing else {
            return params.to_params(kind);
        };
        let original = &editing.original.params;
        let baseline = &self.draft.baseline().params;
        let (context_window_tokens, max_output_tokens) = params.limits()?;
        let reasoning = if params.mode == baseline.mode
            && params.effort == baseline.effort
            && params.budget == baseline.budget
        {
            original.reasoning
        } else {
            // Validate the reasoning choice separately from the visibility toggle.
            params.reasoning_choice(kind)?
        };
        let reasoning_visibility = if params.hidden == baseline.hidden {
            original.reasoning_visibility
        } else {
            params.visibility(kind)?
        };
        Ok(ProfileParams {
            context_window_tokens,
            max_output_tokens,
            temperature_milli: original.temperature_milli,
            reasoning,
            reasoning_visibility,
        })
    }

    pub(super) fn checked_routing(&self, model: &str) -> Result<OpenRouterView, RoutingIssue> {
        let original = self
            .editing
            .as_ref()
            .and_then(|editing| editing.original.provider.openrouter());
        let baseline = original.map(|value| (&self.draft.baseline().routing, value));
        self.routing.to_view(model, baseline)
    }
}
