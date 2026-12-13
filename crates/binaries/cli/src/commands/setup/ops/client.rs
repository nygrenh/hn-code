//! [`Ops`](super::Ops) over a real client runtime.
use crate::prelude::*;

use std::path::PathBuf;

use client_runtime::re_exports::MasterId;
use client_state::view::{
    ApprovalTimeoutChange, CatalogRefresh, DataCollection, Intent, IntentReply, MAX_MODEL_PAGE,
    ModelsQuery, Mutation, OpenRouterView, PageCursor, PageReset, ProfileChange, ProfileParams,
    ProviderView, Q, ReadRequest, SecretBytes, SessionPolicyChoice,
};
use process_base::{InviteRequest, LocalMaster};
use zeroize::Zeroizing;

use super::super::facts::{
    Facts, NewProfile, NewSession, PolicyChange, PolicyFacts, ProfileRow, ProjectRow, SessionLite,
    Timeout,
};
use super::{ModelPage, Ops, read};
use crate::args::{MastersAdd, ProviderArg};
use crate::client::{Client, Warnings, blocking, is_loopback};
use crate::commands::{masters, unexpected};
use crate::config::Settings;
use crate::invite;

/// How long a reachability probe waits.
const PROBE: std::time::Duration = std::time::Duration::from_secs(5);

/// Setup operations on a real master.
pub(in crate::commands::setup) struct ClientOps {
    settings: Settings,
    data_dir: PathBuf,
    open: Option<(Client, MasterId)>,
}

impl ClientOps {
    pub(in crate::commands::setup) const fn new(settings: Settings, data_dir: PathBuf) -> Self {
        Self {
            settings,
            data_dir,
            open: None,
        }
    }

    fn client(&mut self) -> Result<(&mut Client, MasterId), Error> {
        self.open
            .as_mut()
            .map(|(client, master)| (client, *master))
            .ok_or_else(|| cli_err!(Runtime, "no master is connected yet"))
    }
}

impl Ops for ClientOps {
    async fn start_local(&mut self, invite: bool) -> Result<Option<Zeroizing<String>>, Error> {
        let data_dir = self.data_dir.clone();
        let timeout = self.settings.timeout();
        let request = if invite {
            InviteRequest::Mint
        } else {
            InviteRequest::None
        };
        blocking(move || {
            LocalMaster::locate()
                .start_background(&data_dir, timeout, request)
                .map(|uri| uri.map(Zeroizing::new))
                .map_err(|error| {
                    cli_err!(
                        Runtime,
                        format!("the hn-code server could not start: {}", error.message()),
                        error
                    )
                })
        })
        .await
    }

    async fn pair(&mut self, link: &str, device_name: &str) -> Result<String, Error> {
        let parts = invite::from_uri(link)
            .map_err(|_error| cli_err!(Usage, "that is not a valid hn-code connection link"))?;
        let master = parts.master().to_string();
        // The server of this computer gets a name that says so, not its invite's label.
        let local = parts
            .endpoints()
            .first()
            .is_some_and(|endpoint| is_loopback(endpoint));
        let args = MastersAdd {
            label: local.then(|| String::from("This computer")),
            device_name: Some(device_name.to_owned()),
            master_key: None,
            endpoint: Vec::new(),
            invite_id: None,
        };
        masters::pair_parts(&self.settings, args, parts).await?;
        Ok(master)
    }

    async fn open(&mut self, master: &str) -> Result<Facts, Error> {
        if let Some((client, _)) = self.open.take() {
            client.shutdown().await;
        }
        let settings = self.settings.clone().with_master(Some(master.to_owned()));
        let mut client = Client::start(&settings).await?;
        client.set_warnings(Warnings::Caller);
        let result = async {
            let id = client.select_master(Some(master))?;
            client.ready(id).await?;
            Ok((id, read::facts(&mut client, id).await?))
        }
        .await;
        match result {
            Ok((id, facts)) => {
                self.open = Some((client, id));
                Ok(facts)
            }
            Err(error) => {
                client.shutdown().await;
                Err(error)
            }
        }
    }

    async fn catalogue(
        &mut self,
        provider: ProviderArg,
        after: Option<PageCursor>,
    ) -> Result<ModelPage, Error> {
        let (client, master) = self.client()?;
        let query = ModelsQuery {
            provider: provider.into(),
            text: None,
            require: Vec::new(),
            refresh: CatalogRefresh::Cached,
            after,
            limit: MAX_MODEL_PAGE,
        };
        let IntentReply::Models(page) = client
            .request(Intent::Read(ReadRequest::ListModels(master, query)))
            .await?
        else {
            return Err(unexpected());
        };
        let page = *page;
        Ok(ModelPage {
            reset: page.reset == PageReset::Reset,
            next: page.next,
            models: page.models,
        })
    }

    async fn probe_local(
        &mut self,
        base_url: &str,
        secret: Option<&str>,
    ) -> Result<client_state::view::ProbedLocalModelsView, Error> {
        let (client, master) = self.client()?;
        let secret = secret.map(|key| SecretBytes::new(key.as_bytes().to_vec()));
        let reply = client
            .request(Intent::ProbeLocalModels {
                master,
                base_url: base_url.trim().to_owned(),
                secret,
            })
            .await?;
        let IntentReply::ProbedLocalModels(view) = reply else {
            return Err(unexpected());
        };
        Ok(*view)
    }

    async fn verify_local_profile(&mut self, profile: &ProfileRow) -> Result<bool, Error> {
        let (client, master) = self.client()?;
        let reply = client
            .request(Intent::Read(ReadRequest::ListLocalModels(
                master, profile.id,
            )))
            .await?;
        let IntentReply::LocalModels(view) = reply else {
            return Err(unexpected());
        };
        Ok(
            view.status == client_state::view::LocalModelListStatus::Listed
                && view.models.iter().any(|model| model.id == profile.model),
        )
    }

    async fn rename_device(&mut self, name: &str) -> Result<(), Error> {
        let (client, master) = self.client()?;
        let device = client
            .own_device(master)
            .ok_or_else(|| cli_err!(Runtime, "this device's id on the master is unknown"))?;
        client
            .request(Intent::Mutate(Mutation::RenameDevice {
                master,
                device,
                name: name.to_owned(),
            }))
            .await
            .map(drop)
    }

    async fn add_profile(&mut self, profile: &NewProfile) -> Result<ProfileRow, Error> {
        let (client, master) = self.client()?;
        let provider = if profile.openrouter {
            ProviderView::OpenRouter(Box::new(OpenRouterView {
                fallback_models: profile.fallbacks.clone(),
                data_collection: profile.deny_data_collection.then_some(DataCollection::Deny),
                ..OpenRouterView::default()
            }))
        } else {
            ProviderView::OpenAi
        };
        let reply = client
            .request(Intent::Mutate(Mutation::AddProfile {
                master,
                name: profile.name.clone(),
                provider,
                model: profile.model.clone(),
                base_url: profile.base_url.clone(),
                params: ProfileParams {
                    reasoning: profile.reasoning,
                    context_window_tokens: profile.context_window_tokens,
                    ..ProfileParams::default()
                },
                secret: profile
                    .key
                    .as_ref()
                    .map(|key| SecretBytes::new(key.as_bytes().to_vec())),
            }))
            .await?;
        let IntentReply::Profile(view, _) = reply else {
            return Err(unexpected());
        };
        Ok(ProfileRow {
            id: *view.id.id(),
            name: view.name,
            model: view.model,
        })
    }

    async fn register_project(
        &mut self,
        name: &str,
        path: &str,
        branch: Option<&str>,
    ) -> Result<ProjectRow, Error> {
        let (client, master) = self.client()?;
        let reply = client
            .request(Intent::Mutate(Mutation::RegisterProject {
                master,
                name: name.to_owned(),
                repo_path: path.to_owned(),
                default_branch: branch.map(str::to_owned),
            }))
            .await?;
        let IntentReply::Project(view, _) = reply else {
            return Err(unexpected());
        };
        Ok(ProjectRow {
            id: *view.id.id(),
            name: view.name,
            path: view.repo_path,
        })
    }

    async fn create_session(&mut self, session: &NewSession) -> Result<SessionLite, Error> {
        let (client, master) = self.client()?;
        let reply = client
            .request(Intent::Mutate(Mutation::CreateSession {
                project: Q::new(master, session.project),
                title: session.title.clone(),
                policy: Some(SessionPolicyChoice {
                    mode: session.mode,
                    default_profile: session.profile,
                }),
            }))
            .await?;
        let IntentReply::Session(row, _) = reply else {
            return Err(unexpected());
        };
        Ok(SessionLite {
            id: *row.id.id(),
            project: row.project,
            title: row.title,
            created: read::stamp(&row.created_at.to_string()),
        })
    }

    async fn create_invite(&mut self, label: &str, ttl_s: u32) -> Result<Zeroizing<String>, Error> {
        let (client, master) = self.client()?;
        let reply = client
            .request(Intent::Mutate(Mutation::CreateInvite {
                master,
                label: label.to_owned(),
                ttl_s,
            }))
            .await?;
        let IntentReply::InviteCreated(created) = reply else {
            return Err(unexpected());
        };
        Ok(Zeroizing::new(created.link.reveal().to_owned()))
    }

    async fn policy_facts(&mut self, session: &SessionLite) -> Result<PolicyFacts, Error> {
        let (client, master) = self.client()?;
        let reply = client
            .request(Intent::Read(ReadRequest::GetSession(Q::new(
                master, session.id,
            ))))
            .await?;
        let IntentReply::SessionDetail(detail) = reply else {
            return Err(unexpected());
        };
        Ok(PolicyFacts {
            mode: detail.mode,
            profile: detail.default_profile,
        })
    }

    async fn set_policy(&mut self, change: PolicyChange) -> Result<(), Error> {
        let (client, master) = self.client()?;
        client
            .request(Intent::Mutate(Mutation::SetPolicy {
                session: Q::new(master, change.session),
                mode: change.mode,
                default_profile: change
                    .profile
                    .map_or(ProfileChange::Keep, ProfileChange::Set),
                add_rules: Vec::new(),
                remove_rules: Vec::new(),
                approval_timeout: match change.timeout {
                    Timeout::Keep => ApprovalTimeoutChange::Keep,
                    Timeout::Seconds(seconds) => ApprovalTimeoutChange::Seconds(seconds),
                    Timeout::Unlimited => ApprovalTimeoutChange::Unlimited,
                },
            }))
            .await
            .map(drop)
    }

    async fn probe(&mut self) -> Result<(), Error> {
        let (client, master) = self.client()?;
        match tokio::time::timeout(PROBE, client.ready(master)).await {
            Ok(result) => result,
            Err(_elapsed) => Err(cli_err!(Unreachable, "the hn-code server did not answer")),
        }
    }

    async fn shutdown(&mut self) {
        if let Some((client, _)) = self.open.take() {
            client.shutdown().await;
        }
    }
}
