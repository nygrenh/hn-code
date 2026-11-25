//! The form becomes an `AddProfile` or, while editing, an `UpdateProfile`.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{
    BaseUrlChange, Intent, Mutation, ProfileParams, ProviderKind, ProviderView, SecretBytes,
};

use crate::app::App;
use crate::model::Model;
use crate::projects::Tracked;

use super::{Editing, MAX_PROFILE_NAME, ParamsDraft, ProfileForm, RoutingDraft};

/// A form that passed the local checks.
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
        let master = self.target(model).ok_or("Choose a master")?;
        let name = self.name.trim();
        if name.is_empty() || name.len() > MAX_PROFILE_NAME {
            return Err("The name must be 1 to 64 bytes");
        }
        let kind = self.kind.ok_or("Choose a provider")?;
        let model_name = self.model.trim();
        if model_name.is_empty() {
            return Err("The model is required");
        }
        let base_url = self.base_url.trim();
        if !(base_url.is_empty()
            || base_url.starts_with("https://")
            || base_url.starts_with("http://"))
        {
            return Err("The base URL must start with http:// or https://");
        }
        let provider = match kind {
            ProviderKind::OpenAi => ProviderView::OpenAi,
            ProviderKind::OpenRouter => {
                ProviderView::OpenRouter(Box::new(self.routing.to_view(model_name)?))
            }
            _ => return Err("This provider needs a newer Tau"),
        };
        Ok(Checked {
            master,
            name: name.to_owned(),
            provider,
            model: model_name.to_owned(),
            base_url: (!base_url.is_empty()).then(|| base_url.to_owned()),
            params: self.params.to_params(kind)?,
        })
    }

    /// The edit to send: only what differs from the listed profile; `None` when nothing does.
    fn update(&self, editing: &Editing, checked: Checked) -> Option<Mutation> {
        let was = &editing.original;
        let changed = |new: &str, old: &str| (new != old).then(|| new.to_owned());
        let base_url = match (&checked.base_url, &was.base_url) {
            (new, old) if new == old => BaseUrlChange::Keep,
            (Some(url), _) => BaseUrlChange::Set(url.clone()),
            (None, _) => BaseUrlChange::Clear,
        };
        // Drafts are compared, so codes this build does not know are kept unless edited.
        let params = (self.params != ParamsDraft::from(&was.params)).then_some(checked.params);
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
}

impl App {
    /// Sends the form; a typed key leaves the form whether or not it is sent.
    pub(super) fn profile_submit(&mut self) {
        let Some(form) = &mut self.profiles else {
            return;
        };
        let typed = form.secret.take();
        if form.adding {
            return;
        }
        let checked = match form.check(&self.model) {
            Ok(checked) => checked,
            Err(why) if form.editing.is_some() => {
                form.note = Some(why.into());
                return;
            }
            Err(why) => {
                form.note = Some(format!("{why}; type the API key again"));
                return;
            }
        };
        let master = checked.master;
        let (intent, tracked) = if let Some(editing) = &form.editing {
            let Some(edit) = form.update(editing, checked) else {
                form.note = Some("Nothing changed".into());
                return;
            };
            (edit, Tracked::UpdateProfile(master))
        } else {
            let key = typed.expose().trim();
            let secret = (!key.is_empty()).then(|| SecretBytes::new(key.as_bytes().to_vec()));
            let add = Mutation::AddProfile {
                master,
                name: checked.name,
                provider: checked.provider,
                model: checked.model,
                base_url: checked.base_url,
                params: checked.params,
                secret,
            };
            (add, Tracked::AddProfile(master))
        };
        drop(typed);
        let editing = matches!(tracked, Tracked::UpdateProfile(_));
        let sent = self.catalog_submit(Intent::Mutate(intent), tracked);
        if let Some(form) = &mut self.profiles {
            form.adding = sent;
            form.note = Some(match (sent, editing) {
                (true, true) => "Saving…".into(),
                (true, false) => "Adding…".into(),
                (false, true) => "Changes not sent".into(),
                (false, false) => "Profile not sent; type the API key again".into(),
            });
        }
    }
}
