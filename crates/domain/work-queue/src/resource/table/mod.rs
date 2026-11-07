//! The all-or-nothing resource table.
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};

use id_base::{ProfileId, ProjectId};

use crate::{Resource, ResourceMode, ResourceRequest};

/// How many slots of each counted resource this table may hand out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResourceCapacity {
    /// Process slots.
    pub max_processes: u32,
    /// Call slots per model profile.
    pub max_model_per_profile: u32,
    /// Executing-session slots available to this session.
    pub session_active: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WorktreeHold {
    Free,
    Shared(u32),
    Exclusive,
}

/// Proof of acquired resources; give it back through [`ResourceTable::release`].
#[derive(Debug, Eq, PartialEq)]
#[must_use = "dropping a holding leaks its resources from the table"]
pub struct Holding(ResourceSet);

impl Holding {
    /// Returns the held resources.
    pub fn resources(&self) -> &ResourceSet {
        &self.0
    }
}

/// What is held right now.
///
/// `session-active` is per session: the first holder takes the slot and later
/// holders share it, so it is held while the session has at least one running item.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceTable {
    capacity: ResourceCapacity,
    worktree: WorktreeHold,
    repos: BTreeSet<ProjectId>,
    processes: u32,
    models: BTreeMap<ProfileId, u32>,
    session_holders: u32,
}

impl ResourceTable {
    /// Creates an empty table.
    pub fn new(capacity: ResourceCapacity) -> Self {
        Self {
            capacity,
            worktree: WorktreeHold::Free,
            repos: BTreeSet::new(),
            processes: 0,
            models: BTreeMap::new(),
            session_holders: 0,
        }
    }

    /// Returns the first resource in acquisition order that `resources` cannot get.
    pub fn first_unavailable(&self, resources: &ResourceSet) -> Option<Resource> {
        resources
            .iter()
            .find(|request| !self.is_free(request))
            .map(|request| *request.resource())
    }

    /// Acquires every resource in `resources`, or none of them.
    ///
    /// A blocked caller holds nothing while it waits, so no hold-and-wait cycle can form.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::ResourceBusy`] naming the first unavailable resource
    /// in acquisition order. The table is unchanged.
    pub fn acquire_all(&mut self, resources: &ResourceSet) -> Result<Holding, Error> {
        if let Some(resource) = self.first_unavailable(resources) {
            return Err(work_queue_err!(
                ResourceBusy { resource },
                format!("{} is busy", resource.kind())
            ));
        }
        self.take_all(resources);
        Ok(Holding(resources.clone()))
    }

    /// Takes resources the caller checked with [`Self::first_unavailable`].
    pub(crate) fn take_all(&mut self, resources: &ResourceSet) {
        for request in resources.iter() {
            self.take(request);
        }
    }

    /// Gives back a holding.
    pub fn release(&mut self, holding: Holding) {
        for request in holding.0.iter() {
            self.give_back(request);
        }
    }

    fn is_free(&self, request: &ResourceRequest) -> bool {
        match request.resource() {
            Resource::Worktree => match request.mode() {
                ResourceMode::Shared => self.worktree != WorktreeHold::Exclusive,
                _ => self.worktree == WorktreeHold::Free,
            },
            Resource::Repo(project) => !self.repos.contains(project),
            Resource::Process => self.processes < self.capacity.max_processes,
            Resource::Model(profile) => {
                self.models.get(profile).copied().unwrap_or(0) < self.capacity.max_model_per_profile
            }
            Resource::SessionActive => self.session_holders > 0 || self.capacity.session_active > 0,
        }
    }

    fn take(&mut self, request: &ResourceRequest) {
        match request.resource() {
            Resource::Worktree => {
                self.worktree = match (self.worktree, request.mode()) {
                    (WorktreeHold::Shared(count), ResourceMode::Shared) => {
                        WorktreeHold::Shared(count.saturating_add(1))
                    }
                    (_, ResourceMode::Shared) => WorktreeHold::Shared(1),
                    _ => WorktreeHold::Exclusive,
                };
            }
            Resource::Repo(project) => {
                self.repos.insert(*project);
            }
            Resource::Process => self.processes = self.processes.saturating_add(1),
            Resource::Model(profile) => {
                let used = self.models.entry(*profile).or_insert(0);
                *used = used.saturating_add(1);
            }
            Resource::SessionActive => {
                self.session_holders = self.session_holders.saturating_add(1);
            }
        }
    }

    fn give_back(&mut self, request: &ResourceRequest) {
        match request.resource() {
            Resource::Worktree => {
                self.worktree = match self.worktree {
                    WorktreeHold::Shared(count) if count > 1 => WorktreeHold::Shared(count - 1),
                    _ => WorktreeHold::Free,
                };
            }
            Resource::Repo(project) => {
                self.repos.remove(project);
            }
            Resource::Process => self.processes = self.processes.saturating_sub(1),
            Resource::Model(profile) => {
                if let Some(used) = self.models.get_mut(profile) {
                    *used = used.saturating_sub(1);
                    if *used == 0 {
                        self.models.remove(profile);
                    }
                }
            }
            Resource::SessionActive => {
                self.session_holders = self.session_holders.saturating_sub(1);
            }
        }
    }
}
