//! What the wizards ask of the world: a master and the local machine.
//!
//! [`ClientOps`] talks to a real master; tests plug in a fake.
use crate::prelude::*;

use client_state::view::{ModelView, PageCursor, ProbedLocalModelsView};
use zeroize::Zeroizing;

use super::facts::{
    Facts, NewProfile, NewSession, PolicyChange, PolicyFacts, ProfileRow, ProjectRow, SessionLite,
};
use crate::args::ProviderArg;

pub(super) use client::ClientOps;

mod client;
mod read;

/// One page of a model catalogue.
#[derive(Debug)]
pub(in crate::commands::setup) struct ModelPage {
    pub(in crate::commands::setup) models: Vec<ModelView>,
    pub(in crate::commands::setup) next: Option<PageCursor>,
    /// Earlier pages were cut from an older catalogue and must be dropped.
    pub(in crate::commands::setup) reset: bool,
}

/// Operations of the setup flows. Every call is bounded by the client's
/// request deadline; a dropped call may still take effect on the master.
pub(in crate::commands::setup) trait Ops {
    /// Starts (or reuses) the hn-code server on this computer. With `invite`
    /// it also returns a single-use connection link.
    async fn start_local(&mut self, invite: bool) -> Result<Option<Zeroizing<String>>, Error>;
    /// Pairs this device under `device_name`; returns the master's id.
    async fn pair(&mut self, link: &str, device_name: &str) -> Result<String, Error>;
    /// Connects to the registered master `master` and reads its state.
    async fn open(&mut self, master: &str) -> Result<Facts, Error>;
    /// Reads one catalogue page.
    async fn catalogue(
        &mut self,
        provider: ProviderArg,
        after: Option<PageCursor>,
    ) -> Result<ModelPage, Error>;
    /// Discovers models through an unsaved local endpoint.
    async fn probe_local(
        &mut self,
        base_url: &str,
        secret: Option<&str>,
    ) -> Result<ProbedLocalModelsView, Error>;
    /// Checks the saved profile and credential before the setup flow uses it.
    async fn verify_local_profile(&mut self, profile: &ProfileRow) -> Result<bool, Error>;
    async fn rename_device(&mut self, name: &str) -> Result<(), Error>;
    async fn add_profile(&mut self, profile: &NewProfile) -> Result<ProfileRow, Error>;
    async fn register_project(
        &mut self,
        name: &str,
        path: &str,
        branch: Option<&str>,
    ) -> Result<ProjectRow, Error>;
    async fn create_session(&mut self, session: &NewSession) -> Result<SessionLite, Error>;
    async fn create_invite(&mut self, label: &str, ttl_s: u32) -> Result<Zeroizing<String>, Error>;
    async fn policy_facts(&mut self, session: &SessionLite) -> Result<PolicyFacts, Error>;
    async fn set_policy(&mut self, change: PolicyChange) -> Result<(), Error>;
    /// Whether the connected master still answers.
    async fn probe(&mut self) -> Result<(), Error>;
    /// Drains the client; safe to call twice.
    async fn shutdown(&mut self);
}
