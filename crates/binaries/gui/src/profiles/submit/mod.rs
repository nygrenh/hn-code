//! The draft becomes an `AddProfile` or `UpdateProfile`, then the key is
//! stored in a phase of its own so a failure never costs the typed key.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{
    BaseUrlChange, Intent, Mutation, ProfileParams, ProviderKind, ProviderView, SecretBytes,
};

use crate::app::App;
use crate::model::Model;
use crate::projects::Tracked;
use crate::wizard::PhaseState;

use super::{Editing, MAX_PROFILE_NAME, ParamsDraft, ProfileForm, RoutingDraft, Task};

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
    pub(crate) fn check(&self, model: &Model) -> Result<Checked, &'static str> {
        let master = self
            .target(model)
            .ok_or("Choose which master gets the model")?;
        let name = self.name.trim();
        if name.is_empty() || name.len() > MAX_PROFILE_NAME {
            return Err("The name must be 1 to 64 characters");
        }
        let kind = self.kind.ok_or("Choose a provider")?;
        let model_name = self.model.trim();
        if model_name.is_empty() {
            return Err("Choose a model or type its id");
        }
        let base_url = self.base_url.trim();
        if !(base_url.is_empty()
            || base_url.starts_with("https://")
            || base_url.starts_with("http://"))
        {
            return Err("The address must start with http:// or https://");
        }
        let provider = match kind {
            ProviderKind::OpenAi => ProviderView::OpenAi,
            ProviderKind::OpenRouter => {
                ProviderView::OpenRouter(Box::new(self.routing.to_view(model_name)?))
            }
            _ => return Err("This provider needs a newer hn-code"),
        };
        Ok(Checked {
            master,
            name: name.to_owned(),
            provider,
            model: model_name.to_owned(),
            base_url: (!base_url.is_empty()).then(|| base_url.to_owned()),
            params: self.effective_params().to_params(kind)?,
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
        let params =
            (self.effective_params() != ParamsDraft::from(&was.params)).then_some(checked.params);
        let openrouter = match (&checked.provider, was.provider.openrouter()) {
            (ProviderView::OpenRouter(new), Some(old))
                if self.routing != RoutingDraft::from(old) =>
            {
                Some(new.clone())
            }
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

    /// Whether an edit would send anything: fields or a new key.
    pub(crate) fn has_changes(&self, model: &Model) -> bool {
        let Some(editing) = &self.editing else {
            return true;
        };
        if self.replace_key && !self.secret.is_blank() {
            return true;
        }
        self.check(model)
            .ok()
            .is_none_or(|checked| self.update(editing, checked).is_some())
    }
}
