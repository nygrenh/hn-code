//! Sending a launch's current step.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_present::LaunchStep;
use client_state::re_exports::IdempotencyKey;
use client_state::view::{
    Intent, IntentFailure, Mutation, OpenRouterView, ProfileParams, ProviderKind, ProviderView,
    ReadRequest, SecretBytes, SessionPolicyChoice,
};

use super::{Launch, Model, Project};

impl Launch {
    /// The request of the current step, with its key made once and kept for retries.
    pub(crate) fn intent(&mut self) -> Result<Intent, IntentFailure> {
        let step = self.step().ok_or(IntentFailure::UnknownMaster)?;
        let master = self.master;
        let mutation = match step {
            LaunchStep::Defaults => {
                return Ok(match self.defaults {
                    None => Intent::Read(ReadRequest::GetSessionDefaults(master)),
                    Some(current) => Intent::SetSessionDefaults {
                        master,
                        defaults: client_state::view::SessionDefaults {
                            default_profile: self.profile.or(current.default_profile),
                            ..current
                        },
                    },
                });
            }
            LaunchStep::Profile => {
                let profile = self
                    .spec
                    .profile
                    .as_ref()
                    .ok_or(IntentFailure::UnknownMaster)?;
                let secret = profile.secret.expose().trim();
                Mutation::AddProfile {
                    master,
                    name: profile.name.clone(),
                    provider: match profile.kind {
                        ProviderKind::OpenRouter => {
                            ProviderView::OpenRouter(Box::new(OpenRouterView::default()))
                        }
                        ProviderKind::OpenAi => ProviderView::OpenAi,
                        ProviderKind::Unknown(code) => ProviderView::Unknown(code),
                    },
                    model: profile.model.clone(),
                    base_url: profile.base_url.clone(),
                    params: ProfileParams {
                        context_window_tokens: profile.context,
                        ..ProfileParams::default()
                    },
                    secret: (!secret.is_empty())
                        .then(|| SecretBytes::new(secret.as_bytes().to_vec())),
                }
            }
            LaunchStep::Project => match &self.spec.project {
                Project::Folder { name, path } => Mutation::RegisterProject {
                    master,
                    name: name.clone(),
                    repo_path: path.clone(),
                },
                Project::Known(_) => return Err(IntentFailure::UnknownMaster),
            },
            LaunchStep::Session => Mutation::CreateSession {
                project: match (&self.spec.project, self.project) {
                    (Project::Known(project), _) => *project,
                    (Project::Folder { .. }, Some(project)) => project,
                    (Project::Folder { .. }, None) => return Err(IntentFailure::UnknownMaster),
                },
                title: None,
                policy: match self.spec.model {
                    Model::Profile(profile) => Some(SessionPolicyChoice {
                        mode: None,
                        default_profile: Some(profile),
                    }),
                    Model::Saved => None,
                },
            },
        };
        let key = match self.key {
            Some(key) => key,
            None => {
                let key = IdempotencyKey::random().map_err(|error| {
                    tracing::warn!(%error, "could not generate a submission key");
                    IntentFailure::EntropyUnavailable
                })?;
                self.key = Some(key);
                key
            }
        };
        Ok(Intent::MutateKeyed { mutation, key })
    }
}
