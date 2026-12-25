//! A bounded cache of read resources with independent fetch status.
use crate::prelude::*;

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use id_base::MasterId;

use crate::view::{
    CatalogRefresh, IntentFailure, IntentId, IntentReply, IntentStatus, ReadRequest,
};

/// Whether the resource's value is current or comes from an earlier connection.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum RemoteSource {
    /// Value received from a live connection.
    #[default]
    Live,
    /// Cached value whose freshness has yet to be confirmed.
    Cache,
}

/// Status of the latest fetch, independent of any previous value.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Fetch {
    /// No fetch is active.
    #[default]
    Idle,
    /// Waiting for an answer.
    InFlight,
    /// The fetch failed; a previous value may still be available.
    Failed(IntentFailure),
}

/// A remote resource and the outcome of its latest fetch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Remote<T> {
    /// Last available value, if one has been received.
    pub value: Option<T>,
    /// Latest fetch status.
    pub fetch: Fetch,
    /// Provenance of the value, when present.
    pub source: RemoteSource,
}

impl<T> Default for Remote<T> {
    fn default() -> Self {
        Self {
            value: None,
            fetch: Fetch::Idle,
            source: RemoteSource::Live,
        }
    }
}

impl<T> Remote<T> {
    /// Transforms the value while preserving its provenance and fetch state.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Remote<U> {
        Remote {
            value: self.value.map(f),
            fetch: self.fetch,
            source: self.source,
        }
    }
}

pub(super) const MAX_READS: usize = 256;
pub(super) const MAX_SCRIPT_PAGES: usize = 32;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Read {
    remote: Remote<Arc<IntentReply>>,
    current: Option<IntentId>,
}

/// Resources are keyed by query, including the master and page identity.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Reads {
    by_resource: HashMap<ReadRequest, Read>,
    order: VecDeque<ReadRequest>,
}

impl Reads {
    pub(super) fn get(&self, query: &ReadRequest) -> Remote<Arc<IntentReply>> {
        self.by_resource
            .get(resource_key(query).as_ref())
            .map_or_else(Remote::default, |read| read.remote.clone())
    }

    pub(super) fn begin(&mut self, id: IntentId, query: &ReadRequest, limit: usize) {
        if !bounded_key(query) {
            return;
        }
        let key = resource_key(query).into_owned();
        let read = self.by_resource.entry(key.clone()).or_default();
        read.current = Some(id);
        read.remote.fetch = Fetch::InFlight;
        self.order.retain(|entry| *entry != key);
        self.order.push_back(key);
        if self.order.len() > limit
            && let Some(oldest) = self.order.pop_front()
        {
            self.by_resource.remove(&oldest);
        }
    }

    pub(super) fn apply(&mut self, id: IntentId, status: &IntentStatus) {
        let Some(read) = self
            .by_resource
            .values_mut()
            .find(|read| read.current == Some(id))
        else {
            return;
        };
        match status {
            IntentStatus::Completed(reply) => {
                read.remote = Remote {
                    value: Some(Arc::new(reply.clone())),
                    ..Remote::default()
                };
            }
            IntentStatus::Failed(failure) => {
                read.remote.fetch = Fetch::Failed(failure.clone());
            }
            IntentStatus::Queued | IntentStatus::Uncertain | IntentStatus::Conflict(_) => return,
        }
        read.current = None;
    }

    pub(super) fn disconnected(&mut self, master: MasterId) {
        for (resource, read) in &mut self.by_resource {
            if resource.master() == master && read.remote.value.is_some() {
                read.remote.source = RemoteSource::Cache;
            }
        }
    }

    pub(super) fn forget_session(&mut self, session: Q<id_base::SessionId>) {
        let keep = |query: &ReadRequest| !matches!(query, ReadRequest::ReadChildren { session: target, .. } | ReadRequest::ReadScripts { session: target, .. } | ReadRequest::ReadSummaryChoice { session: target, .. } if *target == session);
        self.by_resource.retain(|resource, _| keep(resource));
        self.order.retain(keep);
    }

    pub(super) fn forget(&mut self, master: MasterId) {
        self.by_resource
            .retain(|resource, _| resource.master() != master);
        self.order.retain(|resource| resource.master() != master);
    }
}

fn resource_key(query: &ReadRequest) -> Cow<'_, ReadRequest> {
    if let ReadRequest::ListModels(master, models) = query
        && matches!(models.refresh, CatalogRefresh::Refresh)
    {
        let mut models = models.clone();
        models.refresh = CatalogRefresh::Cached;
        return Cow::Owned(ReadRequest::ListModels(*master, models));
    }
    Cow::Borrowed(query)
}

fn bounded_key(query: &ReadRequest) -> bool {
    let cursor_fits = |after: &Option<crate::view::PageCursor>| {
        after
            .as_ref()
            .is_none_or(|cursor| cursor.0.len() <= protocol::MAX_PAGE_TOKEN)
    };
    match query {
        // A folder's page and a file's part are out of date soon, and paths may be long.
        ReadRequest::ReadBlob { .. }
        | ReadRequest::ReadToolArgs { .. }
        | ReadRequest::ListScratch { .. }
        | ReadRequest::ReadScratch { .. } => false,
        ReadRequest::ReadChildren { .. }
        | ReadRequest::ReadScripts { .. }
        | ReadRequest::ReadSummaryChoice { .. } => true,
        ReadRequest::ListSessions { after, .. } => cursor_fits(after),
        ReadRequest::SearchSessions { query, .. } => query.len() <= protocol::MAX_TITLE,
        ReadRequest::ListModels(_, models) => {
            cursor_fits(&models.after)
                && models
                    .text
                    .as_ref()
                    .is_none_or(|text| text.len() <= protocol::MAX_MODEL_QUERY)
                && models.require.len() <= protocol::MAX_REQUIRED_PARAMS
        }
        ReadRequest::ListProjects { .. }
        | ReadRequest::GetSession(_)
        | ReadRequest::ListProfiles(_)
        | ReadRequest::GetSessionDefaults(_)
        | ReadRequest::GetProjectEnvironment(_)
        | ReadRequest::InspectEnvironment(_)
        | ReadRequest::ListDevices(_)
        | ReadRequest::ListInvites(_)
        | ReadRequest::GetMasterInfo(_)
        | ReadRequest::ListLocalModels(_, _)
        | ReadRequest::ListQueue { .. }
        | ReadRequest::GetWorkItem { .. }
        | ReadRequest::ListApprovals { .. } => true,
    }
}
